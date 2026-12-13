use super::comms::{Directory, Message, MessageType};

pub const QUEUE_FILE: &str = "message_queue.jsonl";

pub const DEFAULT_MAX_QUEUE: usize = 100;

pub const DEFAULT_EXPIRY_DAYS: u64 = 7;

pub fn queue_path(layout: &crate::storage::Layout, agent: &str) -> Option<std::path::PathBuf> {
    Some(super::identity::install_dir(layout, agent)?.join(QUEUE_FILE))
}

pub fn queue_lock(
    layout: &crate::storage::Layout,
    agent: &str,
) -> Option<crate::storage::lock::Guard> {
    let path = queue_path(layout, agent)?;
    let held = crate::storage::lock::exclusive(&path);
    if !held.was_taken() {
        crate::daemon::log::note(
            layout,
            &format!(
                "the message queue for `{agent}` could not be opened or claimed. Every \
                 change to it reads the whole queue and writes it back, so nothing holds \
                 a second change off and one of the two is lost: a message never \
                 arrives, or one already delivered arrives again."
            ),
        );
    }
    Some(held)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpectedResponse {
    None,
    Result,
}

pub fn expected_response(message_type: MessageType) -> ExpectedResponse {
    match message_type {
        MessageType::Question | MessageType::Delegation => ExpectedResponse::Result,
        MessageType::Status | MessageType::Result => ExpectedResponse::None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Queued {
    pub message: Message,
    pub sent_ts: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueLimits {
    pub max_message_queue: usize,
    pub message_expiry_days: u64,
}

impl QueueLimits {
    pub fn from_config(cfg: Option<&crate::config::Config>) -> QueueLimits {
        let held = |key: &str| {
            cfg.and_then(|c| c.get(key))
                .and_then(|entry| entry.node.as_integer())
                .filter(|value| *value > 0)
        };
        QueueLimits {
            max_message_queue: held("agent_runtime.max_message_queue")
                .map(|value| value as usize)
                .unwrap_or(DEFAULT_MAX_QUEUE),
            message_expiry_days: held("agent_runtime.message_expiry_days")
                .map(|value| value as u64)
                .unwrap_or(DEFAULT_EXPIRY_DAYS),
        }
    }
}

impl Default for QueueLimits {
    fn default() -> QueueLimits {
        QueueLimits {
            max_message_queue: DEFAULT_MAX_QUEUE,
            message_expiry_days: DEFAULT_EXPIRY_DAYS,
        }
    }
}

const SECONDS_PER_DAY: u64 = 86_400;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Queue {
    pub messages: Vec<Queued>,
    unreadable_lines: Vec<String>,
    unread: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SenderError {
    pub sender: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Undelivered {
    pub queued: Queued,
    pub reason: String,
}

pub const NOT_DELIVERED_EVENT: &str = "agent_message_not_delivered";

impl Queue {
    pub fn new() -> Queue {
        Queue::default()
    }

    pub fn len(&self) -> usize {
        self.messages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    pub fn push(
        &mut self,
        message: Message,
        sent_ts: u64,
        limits: &QueueLimits,
    ) -> Vec<Undelivered> {
        self.messages.push(Queued { message, sent_ts });
        let mut dropped = Vec::new();
        while self.messages.len() > limits.max_message_queue {
            let queued = self.messages.remove(0);
            let reason = format!(
                "Message to `{}` dropped: its queue is at capacity ({} messages).",
                queued.message.to, limits.max_message_queue
            );
            dropped.push(Undelivered { queued, reason });
        }
        dropped
    }

    pub fn expire(&mut self, now: u64, limits: &QueueLimits) -> Vec<Undelivered> {
        let window = limits.message_expiry_days.saturating_mul(SECONDS_PER_DAY);
        let mut dropped = Vec::new();
        self.messages.retain(|queued| {
            let age = now.saturating_sub(queued.sent_ts);
            if age >= window {
                dropped.push(Undelivered {
                    queued: queued.clone(),
                    reason: format!(
                        "Message to `{}` expired undelivered after {} days.",
                        queued.message.to, limits.message_expiry_days
                    ),
                });
                false
            } else {
                true
            }
        });
        dropped
    }

    pub fn load(layout: &crate::storage::Layout, agent: &str) -> Queue {
        let Some(path) = queue_path(layout, agent) else {
            return Queue::new();
        };
        let body = match crate::storage::atomic::read_regular_text(&path) {
            Ok(body) => body,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Queue::new(),
            Err(err) => {
                return Queue {
                    unread: Some(format!("{}: {err}", path.display())),
                    ..Queue::new()
                };
            }
        };
        let mut queue = Queue::new();
        for line in body.lines().filter(|line| !line.trim().is_empty()) {
            match decode(line) {
                Some(queued) => queue.messages.push(queued),
                None => queue.unreadable_lines.push(line.to_string()),
            }
        }
        queue
    }

    pub fn queue_read_failure(&self) -> Option<&str> {
        self.unread.as_deref()
    }

    pub fn save(
        &self,
        layout: &crate::storage::Layout,
        agent: &str,
        policy: crate::storage::perms::Policy,
    ) -> std::io::Result<()> {
        let path = queue_path(layout, agent).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "`{agent}` names a directory outside {}, and a message queue is kept \
                     under the directory that holds the agents",
                    layout.agents().display()
                ),
            )
        })?;
        if let Some(why) = &self.unread {
            return Err(std::io::Error::other(format!(
                "the queue already held for `{agent}` could not be read ({why}), and writing \
                 this change would replace every message in it. Nothing was written. Make the \
                 file readable, or move it aside to start the queue again"
            )));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body: String = self
            .unreadable_lines
            .iter()
            .map(|line| format!("{line}\n"))
            .chain(self.messages.iter().map(encode))
            .collect();
        let grows = std::fs::metadata(&path).map_or(true, |held| body.len() as u64 > held.len());
        let _kept_free = match grows {
            true => Some(crate::sandbox::disk::reserve_write(&path, body.len() as u64, None)?),
            false => None,
        };
        crate::storage::atomic::write_replace(
            &path,
            body.as_bytes(),
            policy,
            crate::storage::perms::Class::Data,
        )
    }

    pub fn drain(&mut self) -> Vec<Queued> {
        std::mem::take(&mut self.messages)
    }
}

pub fn clear_delivered(
    layout: &crate::storage::Layout,
    agent: &str,
    delivered: &[Queued],
    policy: crate::storage::perms::Policy,
) -> std::io::Result<()> {
    let _held = queue_lock(layout, agent);
    let mut queue = Queue::load(layout, agent);
    let mut owed: Vec<&Queued> = delivered.iter().collect();
    queue.messages.retain(|held| match owed.iter().position(|read| *read == held) {
        Some(at) => {
            owed.remove(at);
            false
        }
        None => true,
    });
    queue.save(layout, agent, policy)
}

fn encode(queued: &Queued) -> String {
    let value = serde_json::json!({
        "from": queued.message.from,
        "to": queued.message.to,
        "message_type": queued.message.message_type.as_str(),
        "content": queued.message.content,
        "priority": queued.message.priority,
        "sent_from_session": queued.message.sent_from_session,
        "platform_origin": queued.message.platform_origin,
        "approval": queued.message.approval.as_ref().map(super::comms::MessageApproval::value),
        "sent_ts": queued.sent_ts,
    });
    format!("{value}\n")
}

fn decode(line: &str) -> Option<Queued> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    Some(Queued {
        message: Message { approval: value.get("approval").and_then(super::comms::MessageApproval::from_value),
            from: value.get("from")?.as_str()?.to_string(),
            to: value.get("to")?.as_str()?.to_string(),
            message_type: MessageType::parse(value.get("message_type")?.as_str()?)?,
            content: value.get("content")?.as_str()?.to_string(),
            priority: value
                .get("priority")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0),
            platform_origin: match value.get("platform_origin") { None => false, Some(value) => value.as_bool()? }, sent_from_session: value
                .get("sent_from_session")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
        },
        sent_ts: value
            .get("sent_ts")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivered {
    Sync,
    Async,
    ToOperator,
    Denied(SenderError),
}

impl Delivered {
    pub fn as_str(&self) -> &'static str {
        match self {
            Delivered::Sync => "sync",
            Delivered::Async => "async",
            Delivered::ToOperator => "operator",
            Delivered::Denied(_) => "denied",
        }
    }
}

pub fn denial_reason(recipient: &str) -> String {
    format!("Message to {recipient} denied. Not in can_message list and no shared team.")
}

pub fn access_permitted(
    directory: &Directory,
    sender: &str,
    can_message: &[String],
    recipient: &str,
) -> bool {
    if sender == super::team::OPERATOR || recipient == super::team::OPERATOR {
        return true;
    }
    can_message.iter().any(|a| a == recipient) || directory.share_a_team(sender, recipient)
}

pub fn deliver(
    directory: &Directory,
    can_message: &[String],
    message: &Message,
    recipient_active: bool,
) -> Delivered {
    if !access_permitted(directory, &message.from, can_message, &message.to) {
        return Delivered::Denied(SenderError {
            sender: message.from.clone(),
            reason: format!("{} The operator can review shared team membership or deliberately run `resolute agent access grant {} --can-message {}` on the daemon host. The agent must not route around this access rule.", denial_reason(&message.to), message.from, message.to),
        });
    }
    if message.to == super::team::OPERATOR {
        return Delivered::ToOperator;
    }
    if recipient_active {
        Delivered::Sync
    } else {
        Delivered::Async
    }
}

pub fn logged_in(message: &Message, delivery: &Delivered) -> Vec<String> {
    match delivery {
        Delivered::Denied(_) => vec![message.from.clone()],
        Delivered::ToOperator => vec![message.from.clone()],
        Delivered::Sync | Delivered::Async => vec![message.from.clone(), message.to.clone()],
    }
}

pub const DELIVERED_TS_FIELD: &str = "delivered_ts";

pub fn say_it_was_not_delivered(
    layout: &crate::storage::Layout,
    policy: crate::storage::perms::Policy,
    dropped: &[Undelivered],
) -> Vec<String> {
    let mut said = Vec::new();
    for one in dropped {
        said.push(one.reason.clone());
        crate::daemon::log::note(layout, &format!(
            "message from `{}` to `{}` was not delivered: {}",
            one.queued.message.from, one.queued.message.to, one.reason
        ));
        let Some(session_id) = one.queued.message.sent_from_session.as_deref() else {
            continue;
        };
        let mut payload = serde_json::Map::new();
        payload.insert("sender".into(), one.queued.message.from.as_str().into());
        payload.insert("recipient".into(), one.queued.message.to.as_str().into());
        payload.insert(
            "message_type".into(),
            one.queued.message.message_type.as_str().into(),
        );
        payload.insert("reason".into(), one.reason.as_str().into());
        if let Err(err) = append_to_the_senders_log(layout, policy, session_id, payload) {
            crate::daemon::log::note(layout, &format!(
                "the session `{session_id}` that sent it could not be told, so its own log \
                 still says the message was queued: {err}"
            ));
        }
    }
    said
}

fn append_to_the_senders_log(
    layout: &crate::storage::Layout,
    policy: crate::storage::perms::Policy,
    session_id: &str,
    payload: serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    let mut log = crate::events::log::EventLog::open(
        layout,
        session_id,
        policy,
        crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .map_err(|err| err.to_string())?;
    log.append(crate::events::Event::new(
        0,
        crate::events::clock::now_iso8601(),
        session_id.to_string(),
        NOT_DELIVERED_EVENT,
        payload,
    ))
    .map(|_| ())
    .map_err(|err| err.to_string())
}

pub fn message_payload(
    message: &Message,
    delivery: &str,
    delivered_ts: Option<&str>,
) -> serde_json::Map<String, serde_json::Value> {
    let mut payload = serde_json::Map::new();
    payload.insert("sender".into(), message.sender_label().into());
    if let Some(approval) = &message.approval { payload.insert("approval".into(), approval.value()); }
    if let Some(source) = &message.sent_from_session { payload.insert("sent_from_session".into(), source.clone().into()); }
    payload.insert("recipient".into(), message.to.as_str().into());
    payload.insert("message_type".into(), message.message_type.as_str().into());
    payload.insert("content".into(), message.content.as_str().into());
    payload.insert("priority".into(), priority_word(message.priority).into());
    payload.insert("delivery".into(), delivery.into());
    if let Some(ts) = delivered_ts {
        payload.insert(DELIVERED_TS_FIELD.into(), ts.into());
    }
    payload
}

fn priority_word(priority: i64) -> &'static str {
    if priority >= super::scheduler::URGENT_PRIORITY {
        "urgent"
    } else {
        "normal"
    }
}

pub const NO_ENCRYPTION: &str = "The bus is internal to the daemon: same process, same machine, no network transport. Messages \
     are plain text in the event log, subject to secret redaction.";

pub const NO_READ_RECEIPTS: &str = "For sync messages the response, or its absence, is the receipt. For async messages the sender \
     gets no confirmation; the operator can query the queue with `resolute agent messages <name>`.";

pub static CLI_COMMANDS: &[&str] = &[
    "resolute agent messages <name>",
    "resolute agent messages <name> --clear",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queue_that_cannot_be_read_is_not_written_over_by_the_next_message() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-queue-unread-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(&dir);
        let policy = crate::storage::perms::Policy::default();
        let limits = QueueLimits::default();
        let mut held = Queue::new();
        held.push(message("writer", "scout"), 1_000, &limits);
        held.push(message("auditor", "scout"), 1_001, &limits);
        held.save(&layout, "scout", policy).expect("the queue is saved");
        let path = queue_path(&layout, "scout").expect("an agent directory");
        let before = std::fs::read(&path).unwrap();

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read(&path).is_ok();
        let mut queue = Queue::load(&layout, "scout");
        queue.push(message("kestrel", "scout"), 1_002, &limits);
        let saved = queue.save(&layout, "scout", policy);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let after = std::fs::read(&path).unwrap();

        std::fs::write(&path, format!("{}{{not a message\n", String::from_utf8_lossy(&before))).unwrap();
        let mut partly = Queue::load(&layout, "scout");
        assert_eq!(partly.len(), 2, "the two readable messages were not read");
        partly.push(message("kestrel", "scout"), 1_003, &limits);
        partly.save(&layout, "scout", policy).expect("a queue with one unreadable line still takes a message");
        let kept = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(!readable, "the control failed: the queue file could still be read");
        let refused = saved.expect_err("a queue that could not be read was written over");
        assert!(refused.to_string().contains("could not be read"), "{refused}");
        assert_eq!(after, before, "the messages already queued were replaced by the new one");
        assert!(kept.contains("{not a message") && kept.contains("kestrel"), "an unreadable line was dropped from the queue:\n{kept}");
    }

    #[test]
    fn a_growing_queue_is_not_kept_past_the_disk_reserve_and_a_shrinking_one_still_is() {
        let dir = crate::storage::scratch::root().join(format!("resolute-queue-reserve-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(&dir);
        let policy = crate::storage::perms::Policy::default();
        let limits = QueueLimits::default();
        let mut queue = Queue::new();
        queue.push(message("writer", "scout"), 1_000, &limits);
        queue.push(message("writer", "scout"), 1_001, &limits);
        queue.save(&layout, "scout", policy).expect("the control failed: a message was refused with space to spare");
        let delivered = Queue::load(&layout, "scout").messages;
        let held = std::fs::read(queue_path(&layout, "scout").unwrap()).unwrap();
        let space = crate::sandbox::disk::free_space_for_this_thread(|_| Some(1024 * 1024));
        let mut grown = Queue::load(&layout, "scout");
        grown.push(message("writer", "scout"), 1_002, &limits);
        let refused = grown.save(&layout, "scout", policy).expect_err("a message was queued past the disk reserve").to_string();
        assert!(refused.contains("free space"), "the refusal does not say how to fix it: {refused}");
        assert_eq!(std::fs::read(queue_path(&layout, "scout").unwrap()).unwrap(), held, "a refused message changed the queue");
        clear_delivered(&layout, "scout", &delivered[..1], policy).expect("clearing a delivered message was refused for want of space it gives back");
        drop(space);
        assert_eq!(Queue::load(&layout, "scout").messages.len(), 1, "clearing a delivered message under the reserve did not shrink the queue");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_identical_message_in_the_same_second_is_not_cleared_with_the_first() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-queue-twins-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(&dir);
        let policy = crate::storage::perms::Policy::default();
        let limits = QueueLimits::default();
        let mut queue = Queue::new();
        queue.push(message("writer", "scout"), 1_000, &limits);
        queue.save(&layout, "scout", policy).unwrap();
        let delivered = Queue::load(&layout, "scout").messages;
        assert_eq!(delivered.len(), 1, "the fixture: the first message was not queued");
        let mut later = Queue::load(&layout, "scout");
        later.push(message("writer", "scout"), 1_000, &limits);
        later.save(&layout, "scout", policy).unwrap();
        clear_delivered(&layout, "scout", &delivered, policy).unwrap();
        let left = Queue::load(&layout, "scout").messages.len();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(left, 1, "the second message, sent after the first was read, was cleared unread with it");
    }

    #[test]
    fn a_reader_never_sees_the_queue_part_written() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-queue-atomic-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(&dir);
        let policy = crate::storage::perms::Policy::default();
        let agent = "scout";

        let mut queue = Queue::new();
        let limits = QueueLimits::default();
        for n in 0..40 {
            queue.push(message(&format!("sender{n}"), agent), 1_000 + n, &limits);
        }
        queue
            .save(&layout, agent, policy)
            .expect("the queue is saved");

        let path = queue_path(&layout, agent).expect("an agent directory");
        let landed = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            landed.lines().count(),
            queue.messages.len(),
            "the queue on disk is not the queue that was saved"
        );

        let strays: Vec<String> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp"))
            .collect();
        assert!(
            strays.is_empty(),
            "the write left a temporary beside the queue: {strays:?}"
        );

        let mut shorter = Queue::new();
        shorter.push(message("sender0", agent), 1_000, &limits);
        shorter
            .save(&layout, agent, policy)
            .expect("the queue is replaced");
        let replaced = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            replaced.lines().count(),
            1,
            "replacing a long queue with a short one left the tail of the old one"
        );
        assert!(
            Queue::load(&layout, agent).messages.len() == 1,
            "what the reader loads is not what was written"
        );

        let source = include_str!("bus.rs");
        let shipping = crate::reachability::strip_test_blocks(source);
        assert!(
            shipping.contains("crate::storage::atomic::write_replace("),
            "the queue is written by some other route. The assertions above cannot see \
             the difference: after any write completes the bytes are the same either \
             way, and what matters is whether a reader between the two can see the file \
             empty or half written. Only the mechanism says that."
        );
        assert!(
            !shipping.contains("std::fs::write(&path"),
            "the queue is written straight over itself, so a reader that arrives mid-write \
             sees an empty or truncated queue and silently drops the messages in it"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_queue_change_without_the_lock_is_named_wherever_it_is_made_from() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-queue-unlocked-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(&dir);
        let agent = "scout";

        let queue = queue_path(&layout, agent).expect("an agent directory");
        std::fs::create_dir_all(queue.parent().expect("an agent directory")).unwrap();
        let blocked = queue.with_file_name(format!(
            "{}.lock",
            queue.file_name().unwrap().to_string_lossy()
        ));
        let _ = std::fs::remove_file(&blocked);
        std::fs::create_dir(&blocked).unwrap();
        assert!(
            !crate::storage::lock::exclusive(&queue).was_taken(),
            "the lock was taken anyway, so this measures nothing"
        );

        drop(queue_lock(&layout, agent));
        let said = std::fs::read_to_string(layout.root().join("daemon.log")).unwrap_or_default();
        assert!(
            said.contains("could not be opened or claimed"),
            "a queue change made without the lock said nothing: {said}"
        );
        assert!(
            said.contains("a message never arrives, or one already delivered arrives again"),
            "the note does not say what is lost: {said}"
        );
        assert!(
            said.contains(agent),
            "the note does not name the agent: {said}"
        );

        std::fs::remove_dir_all(&blocked).unwrap();
        std::fs::remove_file(layout.root().join("daemon.log")).unwrap();
        drop(queue_lock(&layout, agent));
        let quiet = std::fs::read_to_string(layout.root().join("daemon.log")).unwrap_or_default();
        assert!(
            !quiet.contains("could not be opened"),
            "a change that DID hold the lock reported that it did not: {quiet}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn directory() -> Directory {
        let mut d = Directory::new();
        d.join("scout", "research-team");
        d.join("writer", "research-team");
        d.join("auditor", "compliance");
        d
    }

    pub(super) fn message(from: &str, to: &str) -> Message {
        Message { approval: None,
            from: from.to_string(),
            to: to.to_string(),
            message_type: MessageType::Question,
            content: "is the draft ready?".into(),
            priority: 0,
            platform_origin: false, sent_from_session: None,
        }
    }

    #[test]
    fn a_question_and_a_delegation_both_expect_a_result() {
        assert_eq!(
            expected_response(MessageType::Question),
            ExpectedResponse::Result
        );
        assert_eq!(
            expected_response(MessageType::Delegation),
            ExpectedResponse::Result
        );
    }

    #[test]
    fn a_status_and_a_result_expect_nothing_back() {
        assert_eq!(
            expected_response(MessageType::Status),
            ExpectedResponse::None
        );
        assert_eq!(
            expected_response(MessageType::Result),
            ExpectedResponse::None
        );
    }

    #[test]
    fn a_delegation_carries_no_task_id_and_a_task_assignment_does() {
        let mut payload = message_payload(
            &Message { approval: None,
                from: "coo".into(),
                to: "scout".into(),
                message_type: MessageType::Delegation,
                content: "have a look at the ledger".into(),
                priority: 0,
                platform_origin: false, sent_from_session: None,
            },
            Delivered::Async.as_str(),
            None,
        );
        let event = |payload: &serde_json::Map<String, serde_json::Value>| {
            crate::events::Event::new(
                1,
                crate::events::clock::iso8601(1_000_000_000),
                "s_1".to_string(),
                super::super::comms::MESSAGE_EVENT,
                payload.clone(),
            )
        };
        crate::events::validate(&event(&payload))
            .expect("the validator refuses the delegation this builds");

        payload.insert("task_id".into(), serde_json::json!("t_1"));
        assert!(
            crate::events::validate(&event(&payload)).is_err(),
            "the validator accepted a task_id on an agent_message, so a \
             delegation can be tracked after all"
        );
    }

    #[test]
    fn a_shared_team_is_enough_without_any_grant() {
        assert!(access_permitted(&directory(), "scout", &[], "writer"));
    }

    #[test]
    fn a_can_message_entry_reaches_across_teams() {
        assert!(access_permitted(
            &directory(),
            "scout",
            &["auditor".to_string()],
            "auditor"
        ));
    }

    #[test]
    fn a_denied_message_is_not_delivered_and_the_sender_is_told() {
        let Delivered::Denied(error) =
            deliver(&directory(), &[], &message("scout", "auditor"), true)
        else {
            panic!("cross-team without a grant must be refused");
        };
        assert_eq!(error.sender, "scout");
        assert_eq!(
            error.reason,
            "Message to auditor denied. Not in can_message list and no shared team. The operator can review shared team membership or deliberately run `resolute agent access grant scout --can-message auditor` on the daemon host. The agent must not route around this access rule."
        );
    }

    #[test]
    fn access_is_checked_before_activity() {
        for active in [true, false] {
            assert!(matches!(
                deliver(&directory(), &[], &message("scout", "auditor"), active),
                Delivered::Denied(_)
            ));
        }
    }

    #[test]
    fn the_operator_reaches_everyone_and_everyone_reaches_the_operator() {
        let d = directory();
        assert!(access_permitted(&d, "operator", &[], "auditor"));
        assert!(access_permitted(&d, "scout", &[], "operator"));
    }

    #[test]
    fn a_message_to_the_operator_goes_to_the_cli_not_a_session_log() {
        let sent = message("scout", "operator");
        let delivery = deliver(&directory(), &[], &sent, false);
        assert_eq!(delivery, Delivered::ToOperator);
        assert_eq!(logged_in(&sent, &delivery), vec!["scout".to_string()]);
    }

    #[test]
    fn an_active_recipient_takes_the_message_synchronously() {
        assert_eq!(
            deliver(&directory(), &[], &message("scout", "writer"), true),
            Delivered::Sync
        );
    }

    #[test]
    fn a_dormant_recipient_queues() {
        assert_eq!(
            deliver(&directory(), &[], &message("scout", "writer"), false),
            Delivered::Async
        );
    }

    #[test]
    fn a_delivered_message_lands_in_both_logs() {
        let sent = message("scout", "writer");
        for delivery in [Delivered::Sync, Delivered::Async] {
            assert_eq!(
                logged_in(&sent, &delivery),
                vec!["scout".to_string(), "writer".to_string()]
            );
        }
    }

    #[test]
    fn the_queue_lives_beside_the_agents_manifest() {
        let layout = crate::storage::Layout::at(std::path::Path::new("/home/user/.resolute"));
        let path = queue_path(&layout, "scout").expect("an agent directory");
        assert!(
            path.ends_with("agents/scout/message_queue.jsonl"),
            "{}",
            path.display()
        );
    }

    #[test]
    fn the_queue_bounds_are_the_declared_defaults() {
        let limits = QueueLimits::default();
        assert_eq!(limits.max_message_queue, 100);
        assert_eq!(limits.message_expiry_days, 7);
    }

    #[test]
    fn a_full_queue_drops_the_oldest_and_tells_its_sender() {
        let limits = QueueLimits {
            max_message_queue: 2,
            ..QueueLimits::default()
        };
        let mut queue = Queue::new();
        assert!(
            queue
                .push(message("scout", "writer"), 100, &limits)
                .is_empty()
        );
        assert!(
            queue
                .push(message("coo", "writer"), 200, &limits)
                .is_empty()
        );
        let dropped = queue.push(message("analyst", "writer"), 300, &limits);
        assert_eq!(dropped.len(), 1);
        assert_eq!(dropped[0].queued.message.from, "scout", "the oldest goes, not the newest");
        assert!(dropped[0].reason.contains("at capacity"));
        assert_eq!(queue.len(), 2);
    }

    #[test]
    fn a_queue_under_its_limit_drops_nothing() {
        let mut queue = Queue::new();
        for i in 0..100 {
            assert!(
                queue
                    .push(message("scout", "writer"), i, &QueueLimits::default())
                    .is_empty()
            );
        }
        assert_eq!(queue.len(), 100);
    }

    #[test]
    fn a_message_expires_after_the_declared_window() {
        let limits = QueueLimits::default();
        let mut queue = Queue::new();
        queue.push(message("scout", "writer"), 0, &limits);
        queue.push(message("coo", "writer"), 6 * SECONDS_PER_DAY, &limits);

        let dropped = queue.expire(7 * SECONDS_PER_DAY, &limits);
        assert_eq!(dropped.len(), 1);
        assert_eq!(dropped[0].queued.message.from, "scout");
        assert!(dropped[0].reason.contains("expired undelivered"));
        assert_eq!(queue.len(), 1);
    }

    #[test]
    fn a_message_one_second_short_of_the_window_survives() {
        let limits = QueueLimits::default();
        let mut queue = Queue::new();
        queue.push(message("scout", "writer"), 0, &limits);
        assert!(queue.expire(7 * SECONDS_PER_DAY - 1, &limits).is_empty());
        assert_eq!(queue.len(), 1);
    }

    #[test]
    fn draining_the_queue_clears_it() {
        let mut queue = Queue::new();
        queue.push(message("scout", "writer"), 0, &QueueLimits::default());
        let drained = queue.drain();
        assert_eq!(drained.len(), 1);
        assert!(queue.is_empty());
    }

    #[test]
    fn a_queued_message_keeps_its_original_send_time() {
        let mut queue = Queue::new();
        queue.push(message("scout", "writer"), 1_500, &QueueLimits::default());
        assert_eq!(queue.drain()[0].sent_ts, 1_500);
        assert_eq!(DELIVERED_TS_FIELD, "delivered_ts");
    }

    #[test]
    fn the_bus_carries_plain_text_and_issues_no_receipts() {
        assert!(NO_ENCRYPTION.contains("no network transport"));
        assert!(NO_ENCRYPTION.contains("secret redaction"));
        assert!(NO_READ_RECEIPTS.contains("no confirmation"));
        assert_eq!(CLI_COMMANDS.len(), 2);
    }

    #[test]
    fn two_senders_and_a_delivery_clear_do_not_lose_a_message() {
        let layout = crate::storage::Layout::at(crate::storage::scratch::root().join(format!(
            "resolute-busrace-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        std::fs::create_dir_all(layout.root()).unwrap();

        let mut threads = Vec::new();
        for n in 0..8u32 {
            let layout = layout.clone();
            threads.push(std::thread::spawn(move || {
                let path = queue_path(&layout, "scout").expect("an agent directory");
                let _held = crate::storage::lock::exclusive(&path);
                let mut queue = Queue::load(&layout, "scout");
                let limits = QueueLimits::default();
                queue.push(
                    Message { approval: None,
                        from: format!("sender{n}"),
                        to: "scout".into(),
                        message_type: MessageType::Question,
                        content: format!("message {n}"),
                        priority: 0,
                        platform_origin: false, sent_from_session: None,
                    },
                    1_000 + u64::from(n),
                    &limits,
                );
                queue
                    .save(&layout, "scout", crate::storage::perms::Policy::default())
                    .unwrap();
            }));
        }
        for thread in threads {
            thread.join().expect("a sender panicked");
        }

        let held = Queue::load(&layout, "scout");
        assert_eq!(
            held.messages.len(),
            8,
            "a queued message was lost to a concurrent write: {:?}",
            held.messages
                .iter()
                .map(|q| &q.message.content)
                .collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }
}

#[cfg(test)]
mod limits_from_config {
    use super::*;

    fn loaded(body: &str) -> crate::config::Config {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-queue-limits-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let home = dir.join("home");
        std::fs::create_dir_all(&home).expect("a home");
        std::fs::write(home.join("config.toml"), body).expect("a config");
        let paths = crate::config::load::Paths {
            system_dir: dir.join("no-system-config"),
            user_dir: home,
            project_dir: dir.join("no-project-config"),
        };
        crate::config::load(&paths).expect("the config loads")
    }

    #[test]
    fn the_declared_keys_decide_the_queue_and_the_expiry() {
        let held = loaded("[agent_runtime]\nmax_message_queue = 3\nmessage_expiry_days = 2\n");
        let limits = QueueLimits::from_config(Some(&held));
        assert_eq!(
            limits.max_message_queue, 3,
            "`agent_runtime.max_message_queue` is declared and the queue keeps its own \
             number regardless, so an operator who lowers it sees no change"
        );
        assert_eq!(
            limits.message_expiry_days, 2,
            "`agent_runtime.message_expiry_days` is declared and the queue expires on \
             its own number regardless"
        );
    }

    #[test]
    fn a_message_kept_for_longer_than_the_clock_can_count_does_not_expire() {
        let held = loaded("[agent_runtime]\nmessage_expiry_days = 144115188075855872\n");
        let limits = QueueLimits::from_config(Some(&held));
        assert_eq!(limits.message_expiry_days, 144_115_188_075_855_872, "the fixture's value did not reach the queue");
        let mut queue = Queue::new();
        let now = 1_790_000_000;
        queue.push(super::tests::message("scout", "writer"), now, &limits);
        let dropped = queue.expire(now + 60, &limits);
        assert!(
            dropped.is_empty(),
            "a message the operator asked to keep for ever expired a minute after it was sent: {:?}",
            dropped.iter().map(|d| d.reason.clone()).collect::<Vec<_>>()
        );
        assert_eq!(queue.len(), 1);
    }

    #[test]
    fn an_unset_key_leaves_the_declared_default() {
        let limits = QueueLimits::from_config(None);
        assert_eq!(limits, QueueLimits::default());
        let held = loaded("[daemon]\nlog_level = \"debug\"\n");
        assert_eq!(
            QueueLimits::from_config(Some(&held)),
            QueueLimits::default()
        );
    }

    #[test]
    fn a_queue_built_from_the_config_is_the_one_the_message_tool_uses() {
        let source = include_str!("../tools/exec.rs");
        assert!(
            source.contains("session.queue_limits"),
            "the message tool builds its own limits rather than taking the session's, \
             so the configured numbers reach nothing"
        );
        let message = include_str!("../tools/message.rs");
        let body = crate::reachability::strip_test_blocks(message);
        assert!(
            body.contains("limits: QueueLimits"),
            "the message tool does not take the limits as an argument, so whatever the \
             session resolved from the config cannot reach it"
        );
        assert!(
            !body.contains("QueueLimits::default()"),
            "the message tool builds the built-in numbers for itself, so the argument \
             it is handed decides nothing"
        );
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn message_queues_finish_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"", |path, fifo| {
            let layout = crate::storage::Layout::at(path.parent().unwrap().join("data"));
            let target = queue_path(&layout, "sample").unwrap();
            crate::storage::atomic::regular_file_tests::relocated(path, &target, || {
                assert_eq!(Queue::load(&layout, "sample").unread.is_some(), fifo);
                Ok(())
            }).unwrap();
        });
    }
}

#[cfg(test)]
mod refusal_repair_gate {
    use super::*;

    #[test]
    fn does_the_live_message_denial_name_the_operator_and_access_route() {
        let message = Message { approval: None, from:"sender".into(), to:"recipient".into(), message_type:super::super::comms::MessageType::Status, content:"probe".into(), priority:0, platform_origin:false, sent_from_session:None };
        let directory = Directory::default();
        let Delivered::Denied(denied) = deliver(&directory, &[], &message, false) else { panic!("control did not reach access denial") };
        assert!(denied.reason.contains("operator") && denied.reason.contains("resolute agent access grant sender --can-message recipient"), "{}", denied.reason);
        assert!(matches!(deliver(&directory, &["recipient".into()], &message, false), Delivered::Async));
    }

}

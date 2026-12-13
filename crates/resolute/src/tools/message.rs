use serde_json::{Map, Value, json};

use crate::agents::bus::{self, Delivered, Queue, QueueLimits};
use crate::agents::comms::{Directory, Message, MessageType};

pub const SENT_RECORDS: &str = "sent_messages.jsonl";

pub const OPERATOR: &str = crate::agents::team::OPERATOR;

pub(crate) struct SenderRecord<'a> {
    pub(crate) session: Option<&'a str>,
    pub(crate) call: Option<&'a str>,
    pub(crate) approval: Option<crate::agents::comms::MessageApproval>,
}

pub fn run(
    layout: &crate::storage::Layout,
    policy: crate::storage::perms::Policy,
    sender: &str,
    args: &Map<String, Value>,
    limits: QueueLimits,
    sent_from_session: Option<&str>,
) -> Result<Map<String, Value>, String> {
    run_from_call(layout, policy, sender, args, limits, sent_from_session, None)
}

#[allow(clippy::too_many_arguments)]
pub fn run_from_call(
    layout: &crate::storage::Layout,
    policy: crate::storage::perms::Policy,
    sender: &str,
    args: &Map<String, Value>,
    limits: QueueLimits,
    sent_from_session: Option<&str>,
    call_id: Option<&str>,
) -> Result<Map<String, Value>, String> {
    run_from_call_approved(layout, policy, sender, args, limits, SenderRecord { session:sent_from_session, call:call_id, approval:None })
}

pub(crate) fn run_from_call_approved(
    layout: &crate::storage::Layout,
    policy: crate::storage::perms::Policy,
    sender: &str,
    args: &Map<String, Value>,
    limits: QueueLimits,
    record: SenderRecord<'_>,
) -> Result<Map<String, Value>, String> {
    let SenderRecord { session:sent_from_session, call:call_id, approval } = record;
    let recipient = args
        .get("recipient")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
        .ok_or("SendMessage: `recipient` is required")?;
    let raw_type = args
        .get("message_type")
        .and_then(Value::as_str)
        .ok_or("SendMessage: `message_type` is required")?;
    let message_type = MessageType::parse(raw_type).ok_or_else(|| {
        format!("SendMessage: `{raw_type}` is not a message type. Use question, status, result or delegation.")
    })?;
    let content = args
        .get("content")
        .and_then(Value::as_str)
        .ok_or("SendMessage: `content` is required")?;
    let priority = args.get("priority").and_then(Value::as_i64).unwrap_or(0);

    if recipient == sender {
        return Err(format!(
            "SendMessage: `{sender}` cannot message itself. Use your own notes or the memory tool."
        ));
    }

    if recipient.starts_with("s_") {
        return Err(format!("SendMessage: `{recipient}` is a session id. SendMessage addresses installed agents by name. A Spawn child's answer comes back in the Spawn result when wait is true; follow a running child started with wait false using Process and its session_id. Choose the installed agent's name to send a message."));
    }

    let installed = crate::agents::builtin::known(layout);
    if recipient != OPERATOR && !installed.iter().any(|agent| agent.name == recipient) {
        return Err(format!(
            "SendMessage: no agent named `{recipient}` is installed. \
             Installed agents: {}.", installed.iter().map(|agent| agent.name.as_str()).collect::<Vec<_>>().join(", ")
        ));
    }


    if recipient != OPERATOR && (sender != OPERATOR || sent_from_session.is_some()) {
        let session = sent_from_session.ok_or("SendMessage: no sending session was supplied to carry the wake chain depth. This is a fault in how the session was started, not in the call. The operator preserves this session log and reports the missing execution context to the Resolute maintainer. Changing tool arguments cannot repair it; do not retry")?;
        let depth = crate::agents::wake::session_depth(layout, session)?.saturating_add(1);
        if let Some(why) = crate::agents::admission::depth_refusal(depth) {
            return Err(format!("SendMessage: {why}"));
        }
    }

    let message = Message { approval,
        from: sender.to_string(),
        to: recipient.to_string(),
        message_type,
        content: content.to_string(),
        priority,
        platform_origin: sent_from_session.is_some_and(|session| crate::agents::origin::restricted(layout, session)), sent_from_session: sent_from_session.map(str::to_string),
    };

    let allowed = crate::agents::identity::can_message(layout, sender)
        .map_err(|why| format!("SendMessage: who `{sender}` may message cannot be read. {why}"))?;
    let teams = crate::agents::team::teams_on_disk(layout);
    let recipient_active = crate::agents::inflight::message_readers_open(recipient) > 0;
    let delivered = bus::deliver(&directory(&teams), &allowed, &message, recipient_active);
    let mut displaced: Vec<String> = Vec::new();

    let keep_sent = || -> Result<(), String> {
        if let (Some(session_id), Some(call_id)) = (sent_from_session, call_id) {
            let mut receipt = bus::message_payload(&message, delivered.as_str(), None);
            receipt.insert("session_id".into(), json!(session_id));
            receipt.insert("call_id".into(), json!(call_id));
            receipt.insert("sent_at".into(), json!(crate::events::clock::now_iso8601()));
            let (redactor, _) = crate::session::copies::session_text_policy(layout, session_id)
                .map_err(|why| format!("SendMessage: the message was delivered to `{recipient}`, but its sent record could not be kept: {why}. Do not send it again."))?;
            crate::sandbox::redaction::redact_payload(&redactor, &mut receipt);
            let text = Value::Object(receipt).to_string();
            crate::storage::atomic::append_line(&layout.session(session_id).join(SENT_RECORDS), &text, policy)
                .map_err(|why| format!("SendMessage: the message was delivered to `{recipient}`, but its sent record could not be kept: {why}. Do not send it again."))?;
        }

        Ok(())
    };

    match &delivered {
        Delivered::Denied(err) => {
            return Err(match teams.caveat() {
                None => format!("SendMessage: {}", err.reason),
                Some(caveat) => format!(
                    "SendMessage: {} {caveat} A team the two share may be among them.",
                    err.reason
                ),
            });
        }
        Delivered::Async | Delivered::Sync => {
            let _held = crate::agents::bus::queue_lock(layout, recipient);
            let mut queue = Queue::load(layout, recipient);
            let now = now_secs();
            let mut undelivered = queue.expire(now, &limits);
            undelivered.extend(queue.push(message.clone(), now, &limits));
            queue
                .save(layout, recipient, policy)
                .map_err(|err| format!("SendMessage: could not queue the message: {err}"))?;
            keep_sent()?;
            displaced =
                crate::agents::bus::say_it_was_not_delivered(layout, policy, &undelivered);
        }
        Delivered::ToOperator => {
            let said = crate::sandbox::redaction::Redactor::new()
                .redact(&message.content)
                .0;
            crate::agents::notices::file_a_notice(
                layout,
                sender,
                &format!("to the operator ({}): {said}", message_type.as_str()),
                policy,
            ).map_err(|why| format!("SendMessage: {why}"))?;
            keep_sent()?;
        }
    }

    let mut out = Map::new();
    out.insert("delivered".into(), json!(true));
    out.insert("delivery".into(), json!(delivered.as_str()));
    if !displaced.is_empty() {
        out.insert("displaced".into(), json!(displaced));
    }
    let expects_a_result = bus::expected_response(message_type) == bus::ExpectedResponse::Result;
    let note = match delivered {
        Delivered::Async if expects_a_result => Some(format!(
            "`{recipient}` is not awake. The message waits in its queue, and the answer \
             comes later as a `result` message from `{recipient}`, not in this result."
        )),
        Delivered::Sync if expects_a_result => Some(format!(
            "`{recipient}` is running and takes the message before its next model turn. \
             The answer comes later as a `result` message from `{recipient}`, not in this \
             result."
        )),
        Delivered::ToOperator => Some(
            "The operator sees this as a notice. A notice has no reply path: no answer \
             comes back as a message. To ask the operator and wait for the answer, use \
             AskUser."
                .to_string(),
        ),
        _ => None,
    };
    if let Some(note) = note {
        out.insert("note".into(), json!(note));
    }
    Ok(out)
}

fn directory(teams: &crate::agents::team::Installed) -> Directory {
    let mut directory = Directory::new();
    for (_, package) in &teams.teams {
        for member in &package.team.members {
            directory.join(&member.agent, &package.team.name);
        }
    }
    directory
}

pub fn event_payload(
    sender: &str,
    args: &Map<String, Value>,
    delivered: &str,
) -> Map<String, Value> {
    event_payload_in_session(sender, args, delivered, None)
}

pub fn event_payload_in_session(sender: &str, args: &Map<String, Value>, delivered: &str, session: Option<&str>) -> Map<String, Value> {
    let text = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or_default();
    let raw_type = text("message_type");
    let message = Message { approval: None,
        from: sender.to_string(),
        to: text("recipient").to_string(),
        message_type: MessageType::parse(raw_type).unwrap_or(MessageType::Status),
        content: text("content").to_string(),
        priority: args.get("priority").and_then(Value::as_i64).unwrap_or(0),
        platform_origin: false, sent_from_session: session.map(str::to_string),
    };
    let mut payload = bus::message_payload(&message, delivered, None);
    if MessageType::parse(raw_type).is_none() {
        payload.insert("message_type".into(), json!(raw_type));
    }
    payload
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn sent_record(layout: &crate::storage::Layout, session_id: &str, call_id: &str) -> Option<Value> {
    crate::storage::atomic::read_lines(&layout.session(session_id).join(SENT_RECORDS)).ok()?.lines.iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .rfind(|record| {
            record["session_id"].as_str() == Some(session_id)
                && record["call_id"].as_str() == Some(call_id)
                && record["recipient"].as_str().is_some_and(|to| !to.is_empty())
                && record["content"].is_string()
                && record["sender"].is_string()
                && matches!(record["delivery"].as_str(), Some("async" | "sync" | "operator"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeated_call_id_uses_its_latest_delivery_receipt() {
        let root = crate::storage::scratch::root().join(format!("message-receipts-{}", crate::session::live::new_id()));
        let layout = crate::storage::Layout::at(&root);
        let session = "s_receipts";
        std::fs::create_dir_all(layout.session(session)).unwrap();
        let records: Vec<String> = ["earlier permission", "current permission"].into_iter().map(|sender| json!({"session_id":session,"call_id":"reused","recipient":"reader","content":"Review the result","sender":sender,"delivery":"async"}).to_string()).collect();
        std::fs::write(layout.session(session).join(SENT_RECORDS), records.join("\n") + "\n").unwrap();
        let received = sent_record(&layout, session, "reused").unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(received["sender"], "current permission", "the current call reused an old receipt");
    }


    #[test]
    fn the_payload_is_the_one_the_schema_declares() {
        let mut args = Map::new();
        args.insert("recipient".into(), json!("quill"));
        args.insert("message_type".into(), json!("status"));
        args.insert("content".into(), json!("the table is ready"));

        let event = crate::events::Event::new(
            1,
            crate::events::clock::iso8601(0).to_string(),
            "s_1".to_string(),
            "agent_message",
            event_payload("coo", &args, "async"),
        );
        crate::events::validate(&event)
            .expect("the validator refuses the agent_message this builds");
    }

    #[test]
    fn priority_is_the_logged_word_not_the_wire_number() {
        let word = |n: i64| {
            let mut args = Map::new();
            args.insert("priority".into(), json!(n));
            args.insert("message_type".into(), json!("status"));
            event_payload("coo", &args, "async")
                .get("priority")
                .and_then(Value::as_str)
                .unwrap()
                .to_string()
        };
        assert_eq!(word(0), "normal");
        assert_eq!(word(crate::agents::scheduler::URGENT_PRIORITY), "urgent");
        assert_eq!(word(9), "urgent");
        assert_eq!(
            event_payload("coo", &Map::new(), "async")
                .get("priority")
                .and_then(Value::as_str),
            Some("normal")
        );
    }

    #[test]
    fn the_senders_copy_does_not_claim_a_delivery() {
        let mut args = Map::new();
        args.insert("recipient".into(), json!("quill"));
        args.insert("message_type".into(), json!("question"));
        args.insert("content".into(), json!("is the draft ready?"));
        let payload = event_payload("coo", &args, "async");
        assert!(!payload.contains_key(crate::agents::bus::DELIVERED_TS_FIELD));
    }

    #[test]
    fn an_unknown_message_type_is_not_substituted() {
        let mut args = Map::new();
        args.insert("recipient".into(), json!("quill"));
        args.insert("message_type".into(), json!("gossip"));
        args.insert("content".into(), json!("…"));
        assert_eq!(
            event_payload("coo", &args, "async")
                .get("message_type")
                .and_then(Value::as_str),
            Some("gossip")
        );
    }

    fn rig(tag: &str) -> (crate::storage::Layout, std::path::PathBuf) {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-msg-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = crate::storage::Layout::at(&dir);
        std::fs::create_dir_all(layout.session("s_sender")).unwrap();
        let meta = serde_json::json!({"session_id":"s_sender", "state":"created", "project_path":dir, "model_id":"test/model", "last_seq":0,"log_version":1});
        std::fs::write(layout.session_meta("s_sender"), meta.to_string()).unwrap();
        (crate::storage::Layout::at(&dir), dir)
    }

    fn install(layout: &crate::storage::Layout, name: &str) {
        let dir = crate::agents::identity::install_dir(layout, name).expect("an agent directory");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(crate::agents::identity::MANIFEST_FILE),
            format!(
                "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
                 summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
                 [identity]\nrole = \"researcher\"\npersona = \"It checks.\"\n\n\
                 [runtime]\nmodel = \"test/model\"\n\n\
                 [memory]\nscope = \"agent\"\n\n\
                 [schedule]\ntype = \"event-driven\"\n"
            ),
        )
        .unwrap();
    }

    fn args(recipient: &str, kind: &str, content: &str) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("recipient".into(), json!(recipient));
        m.insert("message_type".into(), json!(kind));
        m.insert("content".into(), json!(content));
        m
    }

    #[test]
    fn does_a_missing_message_context_name_the_maintainer() {
        let (layout, dir) = rig("context-repair");
        install(&layout, "sender");
        install(&layout, "recipient");
        let why = run(&layout, crate::storage::perms::Policy::default(), "sender", &args("recipient", "status", "probe"), QueueLimits::default(), None).unwrap_err();
        let control = run(&layout, crate::storage::perms::Policy::default(), "sender", &args(OPERATOR, "status", "probe"), QueueLimits::default(), None);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(why.contains("operator") && why.contains("maintainer") && why.contains("do not retry"), "{why}");
        assert!(control.is_ok());
    }

    #[test]
    fn a_running_sender_cannot_send_an_agent_message_at_the_depth_bound() {
        let (layout, dir) = rig("send-depth-bound");
        install(&layout, "quill");
        install(&layout, "scout");
        let team = layout.teams().join("depth-team");
        std::fs::create_dir_all(&team).unwrap();
        std::fs::write(team.join(crate::agents::team::MANIFEST_FILE), "[team]\nname = \"depth-team\"\nsummary = \"Depth fixture\"\n[[member]]\nagent = \"scout\"\nrole = \"sender\"\n[[member]]\nagent = \"quill\"\nrole = \"recipient\"\n").unwrap();
        let session = crate::session::live::LiveSession::start(&layout, crate::storage::perms::Policy::default(), 4096, &dir.display().to_string(), "unconfigured", Map::new(), Some("scout"), None, None, None).unwrap();
        std::fs::write(layout.session(session.id()).join("wake_chain.json"), json!({"depth":crate::agents::admission::MAX_WAKE_DEPTH - 1}).to_string()).unwrap();
        let sent = run(&layout, crate::storage::perms::Policy::default(), "scout", &args("quill", "status", "depth-probe"), QueueLimits::default(), Some(session.id()));
        let queued = Queue::load(&layout, "quill").messages.len();
        let operator = run(&layout, crate::storage::perms::Policy::default(), "scout", &args(OPERATOR, "status", "limit reached"), QueueLimits::default(), Some(session.id()));
        std::fs::remove_dir_all(dir).unwrap();
        eprintln!("real SendMessage at depth bound: {sent:?}; queued {queued}; operator notice {operator:?}");
        assert!(matches!(sent, Err(ref why) if why.contains("runaway")), "the sender accepted a message admission would refuse: {sent:?}");
        assert_eq!(queued, 0);
        assert!(operator.is_ok(), "the depth bound blocked reporting to the operator");
    }

    #[test]
    fn a_message_to_a_sleeping_agent_queues_and_survives_the_process() {
        let (layout, dir) = rig("queue");
        install(&layout, "quill");
        let out = run(
            &layout,
            crate::storage::perms::Policy::default(),
            OPERATOR,
            &args("quill", "question", "what did you find?"),
            QueueLimits::default(),
            Some("s_sender"),
        )
        .expect("send");
        assert_eq!(out["delivered"], json!(true));
        assert_eq!(out["delivery"], json!("async"));

        let queue = Queue::load(&layout, "quill");
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.messages[0].message.content, "what did you find?");
        assert_eq!(queue.messages[0].message.from, OPERATOR);
        assert_eq!(
            queue.messages[0].message.message_type,
            MessageType::Question
        );
        assert!(
            queue.messages[0].sent_ts > 0,
            "the send time was not recorded"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_queue_file_is_0600_like_every_other_piece_of_session_data() {
        use std::os::unix::fs::PermissionsExt;
        let (layout, dir) = rig("perms");
        install(&layout, "quill");
        run(
            &layout,
            crate::storage::perms::Policy::default(),
            OPERATOR,
            &args("quill", "status", "running"),
            QueueLimits::default(),
            Some("s_sender"),
        )
        .unwrap();
        let mode =
            std::fs::metadata(bus::queue_path(&layout, "quill").expect("an agent directory"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
        assert_eq!(mode, 0o600, "a message can carry anything the sender knew");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_live_recipient_is_told_sync_and_the_message_waits_for_its_running_session() {
        let (layout, dir) = rig("sync");
        install(&layout, "live-writer");
        let _running = crate::agents::inflight::session_opened("live-writer");
        let out = run(
            &layout,
            crate::storage::perms::Policy::default(),
            OPERATOR,
            &args("live-writer", "status", "the draft is ready"),
            QueueLimits::default(),
            Some("s_sender"),
        )
        .expect("send");
        assert_eq!(out["delivered"], json!(true));
        assert_eq!(out["delivery"], json!("sync"));
        assert_eq!(
            Queue::load(&layout, "live-writer").messages.len(),
            1,
            "a message to a running session was dropped instead of held for it"
        );
        assert!(!out.contains_key("synchronous_response"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_message_to_the_operator_is_never_queued_to_a_file() {
        let (layout, dir) = rig("operator");
        let out = run(
            &layout,
            crate::storage::perms::Policy::default(),
            OPERATOR,
            &args("operator", "result", "finished"),
            QueueLimits::default(),
            Some("s_sender"),
        );
        assert!(out.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_message_an_agent_sends_the_operator_reaches_the_operator() {
        let (layout, dir) = rig("tooperator");
        install(&layout, "quill");
        let out = run_from_call(
            &layout,
            crate::storage::perms::Policy::default(),
            "quill",
            &args("operator", "result", "the survey is done; password=abcdefghijklmnopqrstuvwxyz0123"),
            QueueLimits::default(),
            Some("s_sender"),
            Some("operator-send"),
        )
        .expect("an agent may always message the operator");
        let receipt = sent_record(&layout, "s_sender", "operator-send").unwrap();
        assert_eq!(receipt["recipient"], "operator");
        assert!(receipt["content"].as_str().unwrap().contains("the survey is done"));
        assert!(!receipt.to_string().contains("abcdefghijklmnopqrstuvwxyz0123"));
        assert_eq!(out["delivery"], json!("operator"));
        let note = out["note"].as_str().unwrap_or_default();
        assert!(note.contains("no reply path") && note.contains("AskUser"), "the sender is not told a notice gets no answer: {out:?}");
        let notices = crate::agents::notices::take_for(
            &layout,
            "quill",
            crate::storage::perms::Policy::default(),
        ).unwrap();
        assert_eq!(notices.len(), 1, "the message went nowhere");
        assert!(notices[0].text.contains("the survey is done"), "{:?}", notices[0]);
        assert!(!notices[0].text.contains("abcdefghijklmnop"), "a secret reached the operator's notice: {:?}", notices[0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_denial_says_which_team_could_not_be_read_rather_than_that_none_is_shared() {
        let (layout, dir) = rig("unreadteam");
        install(&layout, "quill");
        install(&layout, "writer");
        let send = |layout: &crate::storage::Layout| {
            run(
                layout,
                crate::storage::perms::Policy::default(),
                "quill",
                &args("writer", "status", "hello"),
                QueueLimits::default(),
                Some("s_sender"),
            )
            .unwrap_err()
        };
        let plain = send(&layout);
        assert!(plain.contains("no shared team"), "{plain}");
        assert!(!plain.contains("could not be read"), "{plain}");
        let team = layout.teams().join("research-team");
        std::fs::create_dir_all(&team).unwrap();
        std::fs::write(team.join(crate::agents::team::MANIFEST_FILE), "[team\nname = ").unwrap();
        let said = send(&layout);
        assert!(said.contains("One team could not be read"), "{said}");
        assert!(said.contains("research-team"), "{said}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_session_recipient_is_answered_with_the_child_result_and_follow_controls() {
        let (layout, dir) = rig("session-recipient");
        let err = run(&layout, crate::storage::perms::Policy::default(), OPERATOR, &args("s_child", "status", "hello"), QueueLimits::default(), Some("s_sender")).unwrap_err();
        assert!(err.contains("session id") && err.contains("Spawn result") && err.contains("Process"), "{err}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_recipient_nobody_installed_is_named_rather_than_denied() {
        let (layout, dir) = rig("missing");
        let err = run(
            &layout,
            crate::storage::perms::Policy::default(),
            OPERATOR,
            &args("nobody", "status", "hello"),
            QueueLimits::default(),
            Some("s_sender"),
        )
        .unwrap_err();
        assert!(err.contains("no agent named"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_agent_cannot_message_itself() {
        let (layout, dir) = rig("self");
        install(&layout, "quill");
        let err = run(
            &layout,
            crate::storage::perms::Policy::default(),
            "quill",
            &args("quill", "status", "hello"),
            QueueLimits::default(),
            Some("s_sender"),
        )
        .unwrap_err();
        assert!(err.contains("cannot message itself"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_message_type_names_the_four_that_work() {
        let (layout, dir) = rig("badtype");
        install(&layout, "quill");
        let err = run(
            &layout,
            crate::storage::perms::Policy::default(),
            OPERATOR,
            &args("quill", "shout", "hello"),
            QueueLimits::default(),
            Some("s_sender"),
        )
        .unwrap_err();
        for kind in ["question", "status", "result", "delegation"] {
            assert!(err.contains(kind), "{err}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_question_to_a_sleeping_agent_says_when_the_answer_will_come() {
        let (layout, dir) = rig("await");
        install(&layout, "quill");
        let out = run(
            &layout,
            crate::storage::perms::Policy::default(),
            OPERATOR,
            &args("quill", "question", "status?"),
            QueueLimits::default(),
            Some("s_sender"),
        )
        .unwrap();
        assert!(
            !out.contains_key("synchronous_response"),
            "a sleeping agent's note was handed back as though the agent had answered"
        );
        let note = out["note"].as_str().unwrap();
        assert!(note.contains("not awake") && note.contains("not in this result"), "{note}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_event_payload_carries_what_agent_message_declares() {
        let payload = event_payload("quill", &args("writer", "delegation", "draft it"), "async");
        assert_eq!(payload["sender"], json!("quill"));
        assert_eq!(payload["recipient"], json!("writer"));
        assert_eq!(payload["message_type"], json!("delegation"));
        assert_eq!(payload["content"], json!("draft it"));
        assert_eq!(payload["priority"], json!("normal"));
        assert_eq!(payload["delivery"], json!("async"));
        assert!(
            payload.get("from_agent").is_none() && payload.get("to_agent").is_none(),
            "no such fields are declared and the validator refuses the whole event"
        );
    }

    #[test]
    fn a_full_queue_drops_the_oldest_and_the_newest_still_lands() {
        let (layout, dir) = rig("full");
        install(&layout, "quill");
        let source = crate::session::live::LiveSession::start(&layout, Default::default(), 4096, &dir.display().to_string(), "unconfigured", Default::default(), None, None, None, None).unwrap();
        for n in 0..(bus::DEFAULT_MAX_QUEUE + 5) {
            run(
                &layout,
                crate::storage::perms::Policy::default(),
                OPERATOR,
                &args("quill", "status", &format!("message {n}")),
                QueueLimits::default(),
                Some(source.id()),
            )
            .unwrap();
        }
        let queue = Queue::load(&layout, "quill");
        assert_eq!(queue.len(), bus::DEFAULT_MAX_QUEUE);
        assert_eq!(
            queue.messages.last().unwrap().message.content,
            format!("message {}", bus::DEFAULT_MAX_QUEUE + 4)
        );
        drop(source);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn an_operator_message_reports_a_failed_notice_store() {
        let started = std::time::Instant::now();
        let (layout, dir) = rig("operator-notice-storage");
        install(&layout, "quill");
        let agent_dir = crate::agents::identity::install_dir(&layout, "quill").unwrap();
        let manifest = agent_dir.join(crate::agents::identity::MANIFEST_FILE);
        let mut text = std::fs::read_to_string(&manifest).unwrap();
        text.push_str("\n[access]\ncan_message = [\"operator\"]\n");
        std::fs::write(&manifest, text).unwrap();
        let policy = crate::storage::perms::Policy::default();
        let normal = run(&layout, policy, "quill", &args(OPERATOR, "status", "first notice"), QueueLimits::default(), Some("s_sender")).unwrap();
        assert_eq!(normal["delivered"], true);
        assert_eq!(crate::agents::notices::take_for(&layout, "quill", policy).unwrap().len(), 1);
        let notices = agent_dir.join("operator-notices.jsonl");
        std::fs::remove_file(&notices).unwrap();
        std::fs::create_dir(&notices).unwrap();
        let failed = run(&layout, policy, "quill", &args(OPERATOR, "status", "second notice"), QueueLimits::default(), Some("s_sender"));
        assert!(failed.is_err(), "the failed notice store claimed delivery: {failed:?}");
        let why = failed.unwrap_err();
        assert!(why.contains("notice") && why.contains("read"), "{why}");
        std::fs::remove_dir_all(dir).unwrap();
        eprintln!("Operator notice delivery measured in {:?}", started.elapsed());
    }

}

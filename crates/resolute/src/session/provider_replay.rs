use serde_json::{Map, Value};
use crate::storage::{Layout, perms::{Class, Policy}};

pub(crate) const PREFIX: &str = "anthropic-replay-";
pub(crate) const TEMP_PREFIX: &str = ".anthropic-replay-";
const FIELD: &str = "signed_anthropic_replay";
pub(crate) const ENDPOINT: &str = "endpoint";

pub(crate) struct Destination {
    serving: Option<String>,
    the_session_changed_endpoint: bool,
}

impl Destination {
    pub(crate) fn for_serving_endpoint_and_events(serving: Option<&crate::gateway::EndpointIdentity>, events: &[crate::events::Event]) -> Self {
        let mut recorded: std::collections::BTreeSet<&str> = events.iter()
            .filter(|event| event.event_type == crate::session::sent::EVENT)
            .filter_map(|event| event.payload.get(ENDPOINT).and_then(Value::as_str))
            .collect();
        if let Some(serving) = serving { recorded.insert(serving.as_str()); }
        Self { serving: serving.map(|serving| serving.as_str().to_string()), the_session_changed_endpoint: recorded.len() > 1 }
    }

    pub(crate) fn unbound() -> Self {
        Self { serving: None, the_session_changed_endpoint: false }
    }

    fn goes_elsewhere(&self, reference: Option<&Value>) -> bool {
        match reference.and_then(|reference| reference.get(ENDPOINT)).and_then(Value::as_str) {
            Some(produced_by) => self.serving.as_deref().is_some_and(|serving| serving != produced_by),
            None => self.the_session_changed_endpoint,
        }
    }
}
const MOST_BYTES: u64 = 16 * 1024 * 1024;

#[cfg(test)]
thread_local! { static REPLAY_READS_AND_HASHES: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) }; }

#[cfg(test)]
pub(crate) fn replay_reads_and_hashes() -> (usize, usize) {
    REPLAY_READS_AND_HASHES.with(std::cell::Cell::get)
}


fn signed(block: &Value) -> bool {
    matches!(block.get("type").and_then(Value::as_str), Some("thinking" | "redacted_thinking"))
}

fn replay_fingerprint(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes).as_ref().iter().map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

fn a_private_replay_record(found: &std::fs::Metadata) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid reads the account identity without accessing borrowed storage.
    let owner = unsafe { libc::geteuid() };
    (found.is_file() && found.uid() == owner && found.mode() & 0o077 == 0 && found.nlink() == 1).then(|| Stamp {
        device: found.dev(),
        inode: found.ino(),
        size: found.len(),
        modified: (found.mtime(), found.mtime_nsec()),
        changed: (found.ctime(), found.ctime_nsec()),
    })
}

fn read_with_its_stamp(path: &std::path::Path) -> std::io::Result<(Vec<u8>, Stamp)> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    let stamp = a_private_replay_record(&file.metadata()?).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "The signed replay must be a regular single-link file owned by this account with mode 0600."))?;
    if stamp.size > MOST_BYTES { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("The signed replay exceeds {MOST_BYTES} bytes."))); }
    let mut bytes = Vec::new();
    file.take(MOST_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MOST_BYTES { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("The signed replay exceeds {MOST_BYTES} bytes."))); }
    Ok((bytes, stamp))
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ValidatedFor {
    path: std::path::PathBuf,
    session: String,
    event_nonce: String,
    fingerprint: String,
}

struct Validated {
    stamp: Stamp,
    parts: Vec<(usize, Value)>,
}

const MOST_VALIDATED_KEPT: usize = 1024;

static VALIDATED: std::sync::Mutex<Option<std::collections::HashMap<ValidatedFor, Validated>>> = std::sync::Mutex::new(None);

fn validated_and_unchanged(key: &ValidatedFor) -> Option<Vec<(usize, Value)>> {
    let now = a_private_replay_record(&std::fs::symlink_metadata(&key.path).ok()?)?;
    let held = VALIDATED.lock().unwrap_or_else(|e| e.into_inner());
    held.as_ref()?.get(key).filter(|kept| kept.stamp == now).map(|kept| kept.parts.clone())
}

fn keep_validated(key: ValidatedFor, stamp: Stamp, parts: &[(usize, Value)]) {
    let mut held = VALIDATED.lock().unwrap_or_else(|e| e.into_inner());
    let kept = held.get_or_insert_with(std::collections::HashMap::new);
    if kept.len() >= MOST_VALIDATED_KEPT && !kept.contains_key(&key) {
        kept.clear();
    }
    kept.insert(key, Validated { stamp, parts: parts.to_vec() });
}

fn replay_file(layout: &Layout, session: &str, token: &str) -> std::io::Result<std::path::PathBuf> {
    if token.is_empty() || token.len() > 100 || !token.chars().all(|letter| letter.is_ascii_alphanumeric() || matches!(letter, '-' | '_')) {
        return Err(std::io::Error::other("The signed replay reference is invalid."));
    }
    Ok(layout.session(session).join(format!("{PREFIX}{token}.json")))
}

pub(crate) fn preserve(layout: &Layout, session: &str, policy: Policy, endpoint: Option<&crate::gateway::EndpointIdentity>, payload: &mut Map<String, Value>) -> std::io::Result<()> {
    let Some(crate::gateway::ProviderContent::Anthropic(blocks)) = payload.get("provider_content").and_then(crate::gateway::ProviderContent::decode_provider_content) else { return Ok(()) };
    let parts: Vec<_> = blocks.into_iter().enumerate().filter(|(_, block)| signed(block)).collect();
    if parts.is_empty() { return Ok(()) }
    let token = super::live::new_id();
    let bytes = serde_json::to_vec(&serde_json::json!({"session": session, "event_nonce": token, "blocks": parts}))?;
    if bytes.len() as u64 > MOST_BYTES { return Err(std::io::Error::other("The signed provider replay exceeds its private storage limit; start a new session with a smaller provider response.")); }
    crate::storage::atomic::write_new(&replay_file(layout, session, &token)?, &bytes, policy, Class::Private)?;
    let mut reference = serde_json::json!({"event_nonce": token, "sha256": replay_fingerprint(&bytes)});
    if let Some(endpoint) = endpoint { reference[ENDPOINT] = Value::String(endpoint.as_str().to_string()); }
    payload.insert(FIELD.into(), reference);
    Ok(())
}

pub(crate) fn discard(layout: &Layout, session: &str, reference: Option<&Value>) -> std::io::Result<()> {
    if let Some(token) = reference.and_then(|reference| reference.get("event_nonce")).and_then(Value::as_str) {
        match std::fs::remove_file(replay_file(layout, session, token)?) {
            Ok(()) => {},
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => {},
            Err(why) => return Err(why),
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn restore(layout: &Layout, session: &str, event: &crate::events::Event, content: &mut Option<crate::gateway::ProviderContent>) -> std::io::Result<()> {
    restore_for_history(layout, session, event, content, true, &Destination::unbound())
}

pub(crate) fn restore_for_history(layout: &Layout, session: &str, event: &crate::events::Event, content: &mut Option<crate::gateway::ProviderContent>, needed: bool, destination: &Destination) -> std::io::Result<()> {
    if destination.goes_elsewhere(event.payload.get(FIELD)) {
        signed_thinking_never_goes_to_another_endpoint(content);
        return Ok(());
    }
    let Some(reference) = event.payload.get(FIELD) else {
        if !needed {
            drop_signed(content);
            return Ok(());
        }
        if let Some(crate::gateway::ProviderContent::Anthropic(blocks)) = content
            && blocks.iter().any(|block| signed(block) && block.to_string().contains("[REDACTED:"))
        { return Err(std::io::Error::other("Legacy signed Anthropic thinking was redacted without a private replay record. Restore the original provider replay, or start a new session; edited thinking cannot be sent.")); }
        return Ok(())
    };
    let restore = || -> std::io::Result<Option<Vec<(usize, Value)>>> {
        if event.session != session { return Err(std::io::Error::other("The signed replay event belongs to a different session.")); }
        let token = reference.get("event_nonce").and_then(Value::as_str).ok_or_else(|| std::io::Error::other("The signed replay reference has no event token."))?;
        let key = ValidatedFor {
            path: replay_file(layout, &event.session, token)?,
            session: event.session.clone(),
            event_nonce: token.to_string(),
            fingerprint: reference.get("sha256").and_then(Value::as_str).unwrap_or_default().to_string(),
        };
        if let Some(parts) = validated_and_unchanged(&key) {
            return Ok(Some(parts));
        }
        #[cfg(test)]
        REPLAY_READS_AND_HASHES.with(|count| { let (reads, hashes) = count.get(); count.set((reads + 1, hashes)); });
        let (bytes, stamp) = match read_with_its_stamp(&key.path) {
            Ok(read) => read,
            Err(why) if !needed && why.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(why) => return Err(why),
        };
        #[cfg(test)]
        REPLAY_READS_AND_HASHES.with(|count| { let (reads, hashes) = count.get(); count.set((reads, hashes + 1)); });
        if key.fingerprint != replay_fingerprint(&bytes) { return Err(std::io::Error::other("The signed replay fingerprint does not match this event.")); }
        let held: Value = serde_json::from_slice(&bytes).map_err(|_| std::io::Error::other("The signed replay is not valid JSON."))?;
        if held.get("session").and_then(Value::as_str) != Some(event.session.as_str()) || held.get("event_nonce").and_then(Value::as_str) != Some(token) { return Err(std::io::Error::other("The signed replay belongs to a different session or event.")); }
        let parts: Vec<(usize, Value)> = serde_json::from_value(held.get("blocks").cloned().unwrap_or(Value::Null)).map_err(|_| std::io::Error::other("The signed replay block table is invalid."))?;
        if parts.is_empty() || parts.iter().any(|(_, block)| !signed(block)) { return Err(std::io::Error::other("The signed replay contains invalid provider parts.")); }
        keep_validated(key, stamp, &parts);
        Ok(Some(parts))
    };
    let mut apply = || -> std::io::Result<()> {
        let Some(parts) = restore()? else {
            drop_signed(content);
            return Ok(());
        };
        let Some(crate::gateway::ProviderContent::Anthropic(blocks)) = content else { return Err(std::io::Error::other("The signed replay has no matching Anthropic content.")); };
        let mut seen = std::collections::BTreeSet::new();
        for (index, block) in parts {
            if !seen.insert(index) { return Err(std::io::Error::other("The signed replay repeats a provider position.")); }
            let target = blocks.get_mut(index).filter(|target| signed(target)).ok_or_else(|| std::io::Error::other("The signed replay provider position is invalid."))?;
            *target = block;
        }
        Ok(())
    };
    apply().map_err(|why| std::io::Error::other(format!("Signed provider replay for session {} event {} is unavailable: {why}. Restore this session's original private signed replay file, send a new message in this session (backups and session copies never carry these private replay files, and the turns before a new message are sent without their signed thinking), or start a new session; edited thinking must not be sent to the provider.", event.session, event.seq)))
}

fn signed_thinking_never_goes_to_another_endpoint(content: &mut Option<crate::gateway::ProviderContent>) {
    drop_signed(content);
}

fn drop_signed(content: &mut Option<crate::gateway::ProviderContent>) {
    if let Some(crate::gateway::ProviderContent::Anthropic(blocks)) = content {
        blocks.retain(|block| !signed(block));
    }
}

pub(crate) fn fault(layout: &Layout, session: &str, events: &[crate::events::Event]) -> Option<String> {
    let after = events.iter().rev().find(|event| event.event_type == "user_msg").map(|event| event.seq);
    fault_after(layout, session, events, after)
}

pub(crate) fn fault_after(layout: &Layout, session: &str, events: &[crate::events::Event], after: Option<u64>) -> Option<String> {
    events.iter().filter(|event| event.event_type == "model_turn").find_map(|event| {
        let mut content = event.payload.get("provider_content").and_then(crate::gateway::ProviderContent::decode_provider_content);
        restore_for_history(layout, session, event, &mut content, after.is_none_or(|seq| event.seq > seq), &Destination::unbound()).err().map(|why| why.to_string())
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn historical_missing_replay_does_not_block_the_active_tool_loop() {
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down("historical signed replay fixture", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let root = crate::storage::scratch::root().join(format!("historical-replay-{}", crate::session::live::new_id()));
        let _cleanup = Fixture(root.clone());
        let layout = crate::storage::Layout::at(root);
        let session = "s_historical_replay";
        std::fs::create_dir_all(layout.session(session)).unwrap();
        let parts = crate::gateway::ProviderContent::Anthropic(vec![serde_json::json!({"type":"thinking", "thinking":"held private thought", "signature":"original-signature"}), serde_json::json!({"type":"text", "text":"public answer"})]);
        let mut payload = serde_json::Map::from_iter([("provider_content".into(), parts.encode_provider_content())]);
        super::preserve(&layout, session, crate::storage::perms::Policy::default(), None, &mut payload).unwrap();
        let event = crate::events::Event::new(1, "now", session, "model_turn", payload);
        let user = crate::events::Event::new(2, "now", session, "user_msg", serde_json::Map::new());
        let reference = event.payload.get(super::FIELD).unwrap();
        let path = super::replay_file(&layout, session, reference["event_nonce"].as_str().unwrap()).unwrap();
        assert!(super::fault(&layout, session, std::slice::from_ref(&event)).is_none());
        std::fs::remove_file(&path).unwrap();
        assert!(super::fault(&layout, session, std::slice::from_ref(&event)).is_some());
        assert!(super::fault(&layout, session, &[event.clone(), user.clone()]).is_none());
        let mut restored = Some(parts.clone());
        super::restore_for_history(&layout, session, &event, &mut restored, false, &super::Destination::unbound()).unwrap();
        let Some(crate::gateway::ProviderContent::Anthropic(blocks)) = restored else { panic!("public provider content disappeared") };
        assert_eq!(blocks, vec![serde_json::json!({"type":"text", "text":"public answer"})]);
        let mut required = Some(parts.clone());
        assert!(super::restore_for_history(&layout, session, &event, &mut required, true, &super::Destination::unbound()).is_err());
        crate::storage::atomic::write_new(&path, b"{}", crate::storage::perms::Policy::default(), crate::storage::perms::Class::Private).unwrap();
        let mut tampered = Some(parts);
        assert!(super::restore_for_history(&layout, session, &event, &mut tampered, false, &super::Destination::unbound()).unwrap_err().to_string().contains("fingerprint"));
        assert!(super::fault_after(&layout, session, &[event, user], Some(2)).unwrap().contains("fingerprint"));
    }

    #[test]
    fn a_missing_replay_names_a_new_message_as_the_way_on_and_a_new_message_is_one() {
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down("signed replay recovery wording", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let root = crate::storage::scratch::root().join(format!("replay-recovery-{}", crate::session::live::new_id()));
        let _cleanup = Fixture(root.clone());
        let layout = crate::storage::Layout::at(root);
        let session = "s_replay_recovery";
        std::fs::create_dir_all(layout.session(session)).unwrap();
        let parts = crate::gateway::ProviderContent::Anthropic(vec![serde_json::json!({"type":"thinking", "thinking":"held private thought", "signature":"original-signature"})]);
        let mut payload = serde_json::Map::from_iter([("provider_content".into(), parts.encode_provider_content())]);
        super::preserve(&layout, session, crate::storage::perms::Policy::default(), None, &mut payload).unwrap();
        let reference = payload.get(super::FIELD).unwrap().clone();
        std::fs::remove_file(super::replay_file(&layout, session, reference["event_nonce"].as_str().unwrap()).unwrap()).unwrap();
        let event = crate::events::Event::new(1, "now", session, "model_turn", payload);
        let refused = super::fault(&layout, session, std::slice::from_ref(&event)).expect("the control failed: a missing replay for the current turn was not refused");
        assert!(refused.contains("send a new message in this session") && refused.contains("never carry these private replay files"), "a refusal after a restored backup did not name the recovery a new message gives: {refused}");
        let user = crate::events::Event::new(2, "now", session, "user_msg", serde_json::Map::new());
        assert!(super::fault(&layout, session, &[event, user]).is_none(), "the recovery the refusal names does not work: a new message still left the session refused");
    }

    #[test]
    fn corrupt_signed_replay_diagnostics_do_not_quote_the_private_body() {
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down("private signed replay diagnostic fixture", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let root = crate::storage::scratch::root().join(format!("private-replay-diagnostic-{}", crate::session::live::new_id()));
        let _cleanup = Fixture(root.clone());
        let layout = crate::storage::Layout::at(root);
        let session = "s_replay_diagnostic";
        std::fs::create_dir_all(layout.session(session)).unwrap();
        let parts = crate::gateway::ProviderContent::Anthropic(vec![serde_json::json!({"type":"thinking", "thinking":"orchardglasspebble", "signature":"original-signature"})]);
        let mut payload = serde_json::Map::from_iter([("provider_content".into(), parts.encode_provider_content())]);
        super::preserve(&layout, session, crate::storage::perms::Policy::default(), None, &mut payload).unwrap();
        let reference = payload.get_mut(super::FIELD).unwrap();
        let path = super::replay_file(&layout, session, reference["event_nonce"].as_str().unwrap()).unwrap();
        let mut held: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        held["blocks"] = serde_json::json!("orchardglasspebble");
        let bytes = serde_json::to_vec(&held).unwrap();
        crate::storage::atomic::write_replace(&path, &bytes, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Private).unwrap();
        reference["sha256"] = serde_json::json!(super::replay_fingerprint(&bytes));
        let event = crate::events::Event::new(1, "now", session, "model_turn", payload);
        let mut content = Some(parts);
        let why = super::restore(&layout, session, &event, &mut content).unwrap_err().to_string();
        assert!(why.contains("block table is invalid") && !why.contains("orchardglasspebble"));
    }

    #[test]
    fn inline_signed_thinking_with_no_endpoint_record_follows_the_sessions_endpoint_changes() {
        let layout = crate::storage::Layout::at(crate::storage::scratch::root().join(format!("inline-legacy-{}", crate::session::live::new_id())));
        let session = "s_inline_legacy";
        let first = crate::gateway::EndpointIdentity::of_adapter_and_base_url("anthropic", "https://first.example.invalid/v1");
        let second = crate::gateway::EndpointIdentity::of_adapter_and_base_url("anthropic", "https://second.example.invalid/v1");
        let parts = crate::gateway::ProviderContent::Anthropic(vec![serde_json::json!({"type":"thinking", "thinking":"inline thought", "signature":"inline-signature"}), serde_json::json!({"type":"text", "text":"public answer"})]);
        let inline = crate::events::Event::new(3, "now", session, "model_turn", serde_json::Map::from_iter([("provider_content".into(), parts.encode_provider_content())]));
        let asked = |seq: u64, endpoint: &crate::gateway::EndpointIdentity| crate::events::Event::new(seq, "now", session, crate::session::sent::EVENT, serde_json::Map::from_iter([(super::ENDPOINT.into(), serde_json::Value::from(endpoint.as_str()))]));
        let kept = |events: &[crate::events::Event], serving: &crate::gateway::EndpointIdentity| {
            let mut content = Some(parts.clone());
            super::restore_for_history(&layout, session, &inline, &mut content, true, &super::Destination::for_serving_endpoint_and_events(Some(serving), events)).unwrap();
            content == Some(parts.clone())
        };
        assert!(kept(&[asked(1, &first)], &first), "the control failed: inline signed thinking was dropped with no endpoint change");
        assert!(!kept(&[asked(1, &first), asked(2, &second)], &first), "inline signed thinking was kept after the session recorded an endpoint change");
        assert!(!kept(&[asked(1, &first)], &second), "inline signed thinking was kept for an endpoint the session had not used");
    }
}

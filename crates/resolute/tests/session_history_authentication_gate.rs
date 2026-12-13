mod common;

use resolute::events::chain;
use resolute::session::live::LiveSession;
use resolute::storage::{Layout, perms::Policy};
use serde_json::Map;

fn history(fixture: &common::Fixture) -> (Layout, String) {
    let layout = Layout::at(fixture.home());
    let mut session = LiveSession::start(&layout, Policy::default(), 4096, fixture.project().to_str().unwrap(), "test/model", Map::new(), None, None, None, None).unwrap();
    session.transition(resolute::session::State::Running, resolute::session::state::Reason::OperatorInitiated).unwrap();
    let id = session.id().to_string();
    drop(session);
    assert!(chain::verify(&layout.session_events(&id)).holds());
    (layout, id)
}

fn imported() -> (common::Fixture, common::Fixture, Layout, String) {
    let source = common::Fixture::new("history-source");
    let target = common::Fixture::new("history-target");
    let (from, id) = history(&source);
    let (into, _) = history(&target);
    std::fs::create_dir_all(into.session(&id)).unwrap();
    for entry in std::fs::read_dir(from.session(&id)).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            std::fs::copy(entry.path(), into.session(&id).join(entry.file_name())).unwrap();
        }
    }
    (source, target, into, id)
}

#[test]
fn history_copied_from_another_install_does_not_verify_as_local() {
    let (_source, _target, layout, id) = imported();
    let verdict = chain::verify(&layout.session_events(&id));
    assert!(!verdict.holds(), "foreign history verified as local: {verdict:?}");
    assert!(verdict.sentence().contains("imported"), "{verdict:?}");
}

#[test]
fn history_copied_from_another_install_cannot_resume_without_owner_acceptance() {
    let (_source, _target, layout, id) = imported();
    let resumed = LiveSession::resume(&layout, Policy::default(), 4096, &id);
    assert!(resumed.is_err(), "foreign history resumed as the owner's history");
    let said = resumed.err().unwrap();
    assert!(said.contains("imported") && said.contains("Manual:"), "{said}");
}

#[test]
fn rewriting_the_whole_public_hash_chain_does_not_authenticate_the_history() {
    let fixture = common::Fixture::new("history-rewritten");
    let (layout, id) = history(&fixture);
    let events = layout.session_events(&id);
    let before = std::fs::read_to_string(&events).unwrap();
    let changed = before.replace("test/model", "forged/model");
    assert_ne!(before, changed);
    std::fs::write(&events, &changed).unwrap();
    let mut previous = chain::anchor(0);
    let mut rewritten = String::from("start 0\n");
    for line in changed.lines() {
        let seq = chain::seq_of(line).unwrap();
        let line_hash = resolute::events::log::sha256(line.as_bytes());
        let running = resolute::events::log::sha256(format!("{previous}\n{seq}\n{}", chain::hex_of(&line_hash)).as_bytes());
        let link = chain::Link { seq, line_hash, running };
        previous = chain::hex_of(&link.running);
        rewritten.push_str(&link.render());
        rewritten.push('\n');
    }
    std::fs::write(events.with_file_name(chain::FILE), rewritten).unwrap();
    let verdict = chain::verify(&events);
    assert!(!verdict.holds(), "a recomputed public chain authenticated rewritten history: {verdict:?}");
}

#[test]
fn a_model_message_is_labeled_as_the_model_rather_than_the_operator() {
    let mut message = resolute::agents::comms::Message { approval: None, from:"operator".into(), to:"reader".into(), message_type:resolute::agents::comms::MessageType::Status, content:"Review the result".into(), priority:0, sent_from_session:Some("session-source".into()), platform_origin:false };
    let label = message.sender_label();
    assert!(label.contains("model") && !label.contains("approved"), "model-sent message is misattributed: {label}");
    message.sent_from_session = None;
    assert_eq!(message.sender_label(), "operator");
}

#[test]
fn an_ordinary_model_session_cannot_reset_its_message_wake_depth() {
    let fixture = common::Fixture::new("ordinary-message-depth");
    let (layout, id) = history(&fixture);
    let package = fixture.root.join("reader-package");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("resolute.toml"), "[agent]\nname = \"reader\"\nversion = \"1.0.0\"\nsummary = \"Reviews sources\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Checks every source\"\n[runtime]\nmodel = \"test/model\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n").unwrap();
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "{}", installed.all());
    std::fs::write(layout.session(&id).join("wake_chain.json"), "{\"depth\":3}").unwrap();
    let args = serde_json::json!({"recipient":"reader", "message_type":"status", "content":"Review the result"}).as_object().unwrap().clone();
    let sent = resolute::tools::message::run_from_call(&layout, Policy::default(), "operator", &args, Default::default(), Some(&id), Some("send-1"));
    assert!(sent.is_err(), "an ordinary model session sent another wake past the chain limit: {sent:?}");
    assert!(sent.unwrap_err().contains("wake"));
}

fn a_message_labels_its_permission(answer: &str, phrase: &str) {
    let provider = common::FakeProvider::start(vec![common::Reply::tool("SendMessage", &serde_json::json!({"recipient":"reader", "message_type":"status", "content":"Review the permission source"}).to_string()), common::Reply::text("Finished.")]);
    let fixture = common::Fixture::new("message-permission-source");
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n", provider.base_url()));
    let package = fixture.root.join("reader-package");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("resolute.toml"), "[agent]\nname = \"reader\"\nversion = \"1.0.0\"\nsummary = \"Reviews sources\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Checks every source\"\n[runtime]\nmodel = \"test/model\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n").unwrap();
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "{}", installed.all());
    let ran = fixture.cli_stdin(&["run", "send the review request"], answer);
    assert!(ran.ok, "{}", ran.all());
    let queued = resolute::agents::bus::Queue::load(&Layout::at(fixture.home()), "reader");
    assert_eq!(queued.messages.len(), 1, "{}", ran.all());
    let label = queued.messages[0].message.sender_label();
    assert!(label.contains("model") && label.contains(phrase), "the message does not identify its real permission source: {label}");
}

#[test]
fn an_individually_permitted_message_names_its_individual_permission() {
    a_message_labels_its_permission("y\n", "individual permission");
}

#[test]
fn owner_acceptance_keeps_imported_provenance_and_allows_continuation() {
    let (_source, target, layout, id) = imported();
    let events = layout.session_events(&id);
    let fingerprint = chain::imported_fingerprint(&events).unwrap();
    assert!(LiveSession::resume(&layout, Policy::default(), 4096, &id).is_err(), "an imported history resumed before owner acceptance");
    let refused = target.cli_stdin(&["sessions", "accept", &id], "accept\n");
    assert!(!refused.ok && !chain::verify(&events).holds(), "a partial confirmation accepted imported history: {}", refused.all());
    let accepted = target.cli_stdin(&["sessions", "accept", &id], &format!("accept {id} {fingerprint}\n"));
    assert!(accepted.ok, "{}", accepted.all());
    assert!(matches!(chain::verify(&events), chain::Verdict::Accepted { source, .. } if source == fingerprint));
    let resumed = LiveSession::resume(&layout, Policy::default(), 4096, &id).unwrap();
    assert!(chain::verify(&events).sentence().contains("Imported history explicitly accepted"));
    assert!(resumed.reopened().iter().any(|notice| notice.contains("Imported history explicitly accepted")));
    drop(resumed);
}

#[test]
fn owner_acceptance_refuses_a_history_that_changed_after_review() {
    let (_source, _target, layout, id) = imported();
    let events = layout.session_events(&id);
    let fingerprint = chain::imported_fingerprint(&events).unwrap();
    let before = std::fs::read_to_string(&events).unwrap();
    std::fs::write(&events, before.replace("test/model", "different/model")).unwrap();
    assert!(chain::accept_imported(&events, &fingerprint, Policy::default()).is_err());
    assert!(!chain::verify(&events).holds());
}

#[test]
fn an_installation_key_is_private_and_cannot_be_replaced_by_a_link() {
    use std::os::unix::fs::PermissionsExt;
    let source = common::Fixture::new("key-file-private");
    let (layout, id) = history(&source);
    let key = layout.root().join(chain::KEY_FILE);
    assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::read(&key).unwrap().len(), 32);
    let outside = source.root.join("outside-key");
    std::fs::rename(&key, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &key).unwrap();
    assert!(!chain::verify(&layout.session_events(&id)).holds());
    assert!(LiveSession::resume(&layout, Policy::default(), 4096, &id).is_err());
}

#[test]
fn a_public_preappend_receipt_cannot_authenticate_an_injected_event() {
    let fixture = common::Fixture::new("unsigned-receipt");
    let (layout, id) = history(&fixture);
    let path = layout.session_events(&id);
    let held = resolute::session::Meta::read(&layout, &id).unwrap();
    let original = std::fs::read_to_string(&path).unwrap();
    let seq = original.lines().count() as u64;
    let event = resolute::events::Event::new(seq, resolute::events::clock::now_iso8601(), &id, "user_msg", serde_json::json!({"content":"unwritten request", "storage":"inline"}).as_object().unwrap().clone());
    let line = event.to_json();
    let head = chain::Chain::beside(&path).head().to_string();
    let receipt = serde_json::json!({"version":1,"session_id":id,"seq":seq,"line_hash":resolute::events::log::sha256_hex(line.as_bytes()),"head":head,"log_bytes":original.len()});
    std::fs::write(path.with_file_name("events.pending"), receipt.to_string()).unwrap();
    std::fs::write(&path, format!("{original}{line}\n")).unwrap();
    assert!(matches!(chain::verify(&path), chain::Verdict::Extended { .. }));
    let resumed = LiveSession::resume(&layout, Policy::default(), 4096, &id);
    assert!(resumed.is_err(), "an unsigned receipt authorized injected history; held state {:?}", held.state);
    assert!(!chain::verify(&path).holds());
}

#[test]
fn accepted_history_keeps_the_exact_spacing_that_was_reviewed() {
    let (_source, _target, layout, id) = imported();
    let events = layout.session_events(&id);
    let before = std::fs::read_to_string(&events).unwrap();
    let spaced = before.lines().map(|line| format!("  {line}\t\n")).collect::<String>();
    assert_ne!(before, spaced);
    std::fs::write(&events, &spaced).unwrap();
    let reviewed = chain::imported_fingerprint(&events).unwrap();
    assert!(chain::accept_imported(&events, &reviewed, Policy::default()).unwrap().holds());
    let resumed = LiveSession::resume(&layout, Policy::default(), 4096, &id).expect("accepted noncanonical JSON must verify from its original lines");
    assert!(std::fs::read_to_string(&events).unwrap().starts_with(&spaced), "resuming silently normalized the reviewed record");
    assert!(chain::verify(&events).holds());
    drop(resumed);
}

#[test]
fn owner_acceptance_refuses_malformed_history_with_recovery_instructions() {
    let (_source, target, layout, id) = imported();
    let events = layout.session_events(&id);
    let before = std::fs::read_to_string(&events).unwrap();
    std::fs::write(&events, format!("{before}not-json\n")).unwrap();
    let reviewed = chain::imported_fingerprint(&events).unwrap();
    let result = target.cli_stdin(&["sessions", "accept", &id], &format!("accept {id} {reviewed}\n"));
    assert!(!result.ok && result.all().contains("Manual: Imported session history"), "malformed history was not refused with its recovery procedure: {}", result.all());
    assert!(!chain::verify(&events).holds());
}


#[test]
fn accepting_history_fingerprints_the_same_read_that_is_signed() {
    use std::io::Read;
    use std::os::{fd::FromRawFd, unix::ffi::OsStrExt};
    let (_source, _target, layout, id) = imported();
    let events = layout.session_events(&id);
    let fingerprint = chain::imported_fingerprint(&events).unwrap();
    // SAFETY: only flags are passed and a fresh descriptor is returned.
    let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
    assert!(fd >= 0);
    // SAFETY: the fresh descriptor is transferred to one owner.
    let mut watcher = unsafe { std::fs::File::from_raw_fd(fd) };
    let path = std::ffi::CString::new(events.as_os_str().as_bytes()).unwrap();
    // SAFETY: the descriptor and nul-terminated path remain valid during the call.
    assert!(unsafe { libc::inotify_add_watch(fd, path.as_ptr(), libc::IN_OPEN | libc::IN_CLOSE_NOWRITE) } >= 0);
    assert!(chain::accept_imported(&events, &fingerprint, Policy::default()).unwrap().holds());
    let mut buffer = [0u8; 4096];
    let mut opens = 0;
    while let Ok(n) = watcher.read(&mut buffer) {
        if n == 0 { break; }
        let mut offset = 0;
        while offset + 16 <= n {
            let mask = u32::from_ne_bytes(buffer[offset + 4..offset + 8].try_into().unwrap());
            let len = u32::from_ne_bytes(buffer[offset + 12..offset + 16].try_into().unwrap()) as usize;
            if mask & libc::IN_OPEN != 0 { opens += 1; }
            offset += 16 + len;
        }
    }
    assert_eq!(opens, 2, "acceptance reread the reviewed history before signing it; only the accepted snapshot and final verification may read it");
    assert!(chain::verify(&events).holds());
}

#[test]
fn accepting_a_session_that_does_not_exist_is_refused_and_creates_nothing() {
    let (_source, target, layout, id) = imported();
    let missing = "no-such-session-anywhere";
    let refused = target.cli_stdin(&["sessions", "accept", missing], "\n");
    let left = layout.session(missing).exists();
    let control = target.cli_stdin(&["sessions", "accept", &id], "accept\n");
    assert!(control.all().contains("Type exactly"), "the control failed: an imported session was not offered the confirmation: {}", control.all());
    assert!(!left, "accepting a session that does not exist created {}", layout.session(missing).display());
    assert_eq!(refused.code, Some(5), "a session that does not exist was not refused as not found: {}", refused.all());
    assert!(refused.all().contains(&format!("There is no session {missing}")) && !refused.all().contains("Type exactly"), "a session that does not exist was offered the accept confirmation: {}", refused.all());
}

use crate::storage::Layout;
use std::io::{BufRead, Read};

const FILE: &str = "platform_origin";

pub(crate) fn of_session(layout: &Layout, session: &str) -> Result<bool, String> {
    let mut current = session.to_string();
    let mut seen = std::collections::HashSet::new();
    for _ in 0..64 {
        if !seen.insert(current.clone()) { break; }
        let path = layout.session(&current).join(FILE);
        match crate::storage::atomic::read_regular_text(&path) {
            Ok(text) if text == "platform\n" => return Ok(true),
            Ok(_) => return Err(format!("The platform origin in {} cannot be read. The operator must repair this session record before delegating work. The manual explains this under \"When a session record cannot be used\".", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("The platform origin in {} cannot be read: {error}. The operator must repair this session record before delegating work. The manual explains this under \"When a session record cannot be used\".", path.display())),
        }
        let events = layout.session_events(&current);
        match crate::storage::atomic::open_regular_file(&events, false) {
            Ok(file) => {
                let mut header = String::new();
                let mut lines = std::io::BufReader::new(file.take(1024 * 1024));
                loop {
                    header.clear();
                    let read = lines.read_line(&mut header)
                        .map_err(|error| format!("The platform origin in {} cannot be read: {error}. The source session record needs repair.", events.display()))?;
                    if read == 0 || !header.trim().is_empty() { break; }
                }
                let event = crate::events::Event::from_json(&header)
                    .map_err(|error| format!("The platform origin in {} cannot be read: {error}. The source session header needs repair.", events.display()))?;
                if event.session != current || event.event_type != "session_start" {
                    return Err(format!("The session header in {} does not identify this session, so its platform origin is unknown. The operator must repair the session header before delegating work.", events.display()));
                }
                if event.payload.get("wake_reason").and_then(serde_json::Value::as_str) == Some(crate::agents::schedule::Wake::PLATFORM_MESSAGE) { return Ok(true); }
            }
            Err(error) => return Err(format!("The platform origin in {} cannot be read: {error}. The operator must repair this session record before delegating work. The manual explains this under \"When a session record cannot be used\".", events.display())),
        }
        let meta = crate::session::Meta::read(layout, &current).filter(|meta| meta.session_id == current)
            .ok_or_else(|| format!("The metadata for session `{current}` cannot identify its platform origin."))?;
        match meta.parent_session {
            Some(parent) => current = parent,
            None => return Ok(false),
        }
    }
    Err("The platform origin cannot be read because the parent chain is cyclic or too long. The operator must repair the session metadata before delegating work.".into())
}

pub(crate) fn restricted(layout: &Layout, session: &str) -> bool {
    match of_session(layout, session) {
        Ok(origin) => origin,
        Err(why) => {
            crate::daemon::log::fault(layout, &format!("Session `{session}` has an unknown platform origin: {why} Delegated work continues restricted by the platform policy."));
            true
        }
    }
}

const NO_SHARED_SHELF: &str = "no_shared_shelf";

const NO_SHARED_WRITES: &str = "no_shared_writes";

const OWN_AGENT_CHAT: &str = "own_agent_chat";

fn mark_the_session(layout: &Layout, session: &str, file: &str, said: &[u8]) -> Result<(), String> {
    crate::storage::atomic::write_replace(&layout.session(session).join(file), said, crate::storage::perms::Policy::configured_for_operator(), crate::storage::perms::Class::Data)
        .map_err(|error| format!("The session could not be marked ({file}): {error}. No turn was run; the operator must repair the session folder."))
}

pub(crate) fn withhold_the_shared_memory(layout: &Layout, session: &str) -> Result<(), String> {
    mark_the_session(layout, session, NO_SHARED_SHELF, b"group chat\n")
}

pub(crate) fn withhold_shared_writes(layout: &Layout, session: &str) -> Result<(), String> {
    mark_the_session(layout, session, NO_SHARED_WRITES, b"group chat\n")
}

pub fn withholds_shared_writes(layout: &Layout, session: &str) -> bool {
    withholds_the_shared_memory(layout, session) || marked_along_the_chain(layout, session, NO_SHARED_WRITES)
}

pub(crate) fn mark_the_own_agents_chat(layout: &Layout, session: &str) -> Result<(), String> {
    mark_the_session(layout, session, OWN_AGENT_CHAT, b"own agent\n")
}

pub(crate) fn carry_the_shelf_marker(layout: &Layout, parent: &str, child: &str) -> Result<Option<String>, String> {
    let proof_withheld = crate::daemon::platform_pairing::carry(layout, parent, child);
    if withholds_shared_writes(layout, parent) { withhold_shared_writes(layout, child)?; }
    if spends_as_the_own_agent(layout, parent) {
        mark_the_own_agents_chat(layout, child)?;
    }
    if withholds_the_shared_memory(layout, parent) { withhold_the_shared_memory(layout, child)?; }
    Ok(proof_withheld)
}

pub fn started_by_a_platform(layout: &Layout, session: &str, events: &[crate::events::Event]) -> bool {
    let woken_by_one = events.iter().find(|event| event.event_type == "session_start").and_then(|start| start.payload.get("wake_reason")).and_then(serde_json::Value::as_str) == Some(crate::agents::schedule::Wake::PLATFORM_MESSAGE);
    woken_by_one
        || std::fs::symlink_metadata(layout.session(session).join(OWN_AGENT_CHAT)).is_ok()
        || std::fs::symlink_metadata(layout.session(session).join(FILE)).is_ok()
}

pub fn spends_as_the_own_agent(layout: &Layout, session: &str) -> bool {
    marked_along_the_chain(layout, session, OWN_AGENT_CHAT)
}

pub fn withholds_the_shared_memory(layout: &Layout, session: &str) -> bool {
    marked_along_the_chain(layout, session, NO_SHARED_SHELF)
}

fn marked_along_the_chain(layout: &Layout, session: &str, file: &str) -> bool {
    let mut current = session.to_string();
    let mut seen = std::collections::HashSet::new();
    for _ in 0..64 {
        if !seen.insert(current.clone()) { return true; }
        match std::fs::symlink_metadata(layout.session(&current).join(file)) {
            Ok(_) => return true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return true,
        }
        match crate::session::Meta::read(layout, &current).and_then(|meta| meta.parent_session) {
            Some(parent) => current = parent,
            None => return false,
        }
    }
    true
}

pub(crate) fn hold(layout: &Layout, session: &str) -> Result<(), String> {
    let path = layout.session(session).join(FILE);
    match crate::storage::atomic::read_regular_text(&path) {
        Ok(text) if text == "platform\n" => return Ok(()),
        Ok(_) => return Err(format!("The platform origin in {} cannot be read. The operator must repair this session record before delegating work. The manual explains this under \"When a session record cannot be used\".", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("The platform origin in {} cannot be read: {error}. The operator must repair this session record before delegating work. The manual explains this under \"When a session record cannot be used\".", path.display())),
    }
    crate::storage::atomic::write_replace(&path, b"platform\n", crate::storage::perms::Policy::configured_for_operator(), crate::storage::perms::Class::Data)
        .map_err(|error| format!("The session's platform origin could not be recorded: {error}. No delegated work was started; the operator must repair the session folder."))
}

#[cfg(test)]
mod tests {
    #[test]
    fn group_write_restrictions_follow_a_child_without_withholding_reads() {
        let root = crate::storage::scratch::root().join(format!("group-write-inheritance-{}", crate::session::live::new_id()));
        let layout = crate::storage::Layout::at(&root);
        super::withhold_shared_writes(&layout, "parent").unwrap();
        super::carry_the_shelf_marker(&layout, "parent", "child").unwrap();
        assert!(super::withholds_shared_writes(&layout, "child"));
        assert!(!super::withholds_the_shared_memory(&layout, "parent"));
        assert!(!super::withholds_the_shared_memory(&layout, "child"));
        assert!(!super::withholds_shared_writes(&layout, "private"));
        std::fs::remove_dir_all(layout.session("parent")).unwrap();
        assert!(super::withholds_shared_writes(&layout, "child"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn platform_origin_follows_the_configured_data_mode() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("origin-data-mode-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = crate::storage::Layout::at(&root);
        let cfg = crate::config::from_str_for_test("file_permissions = \"0640\"\n");
        crate::cli::display_redaction::with_configuration(cfg, || super::hold(&layout, "example").unwrap());
        let mode = std::fs::metadata(layout.session("example").join(super::FILE)).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(mode, 0o640, "platform origin ignored file_permissions");
    }

    #[test]
    fn a_platform_header_and_parent_keep_the_origin_without_a_marker() {
        let began = std::time::Instant::now();
        let root = crate::storage::scratch::root().join(format!("origin-header-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = crate::storage::Layout::at(&root);
        crate::storage::tree::ensure(&layout).unwrap();
        let parent = crate::session::live::LiveSession::start(&layout, Default::default(), 4096, "/project", "unconfigured", Default::default(), Some("scout"), None, Some(crate::agents::schedule::Wake::PLATFORM_MESSAGE), None).unwrap();
        let child = crate::session::live::LiveSession::start(&layout, Default::default(), 4096, "/project", "unconfigured", Default::default(), Some("worker"), None, None, None).unwrap();
        let mut meta = crate::session::Meta::read(&layout, child.id()).unwrap();
        meta.parent_session = Some(parent.id().into());
        meta.write(&layout, Default::default()).unwrap();
        let path = layout.session_events(parent.id());
        let written = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("\n \t\n{written}")).unwrap();
        let parent_origin = super::of_session(&layout, parent.id()).unwrap();
        let child_origin = super::of_session(&layout, child.id()).unwrap();
        super::hold(&layout, child.id()).unwrap();
        let parent_path = layout.session(parent.id());
        drop(parent);
        std::fs::remove_dir_all(parent_path).unwrap();
        let carried = super::of_session(&layout, child.id()).unwrap();
        std::fs::write(layout.session(child.id()).join(super::FILE), "broken").unwrap();
        let refused = super::of_session(&layout, child.id()).is_err();
        drop(child);
        std::fs::remove_dir_all(&root).unwrap();
        eprintln!("Platform origin legacy/child persistence measured in {:?}", began.elapsed());
        assert!(parent_origin && child_origin && carried && refused, "parent={parent_origin}, child={child_origin}, carried={carried}, refused={refused}");
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn origin_markers_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"platform\n", |path| {
            let layout = crate::storage::Layout::at(path.parent().unwrap().join("data"));
            crate::storage::atomic::regular_file_tests::relocated(path, &layout.session("sample").join(FILE), || of_session(&layout, "sample").map(|origin| { assert!(origin); }))
        });
    }

    #[test]
    fn holding_an_origin_refuses_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"platform\n", |path| {
            let layout = crate::storage::Layout::at(path.parent().unwrap().join("data"));
            crate::storage::atomic::regular_file_tests::relocated(path, &layout.session("sample").join(FILE), || hold(&layout, "sample"))
        });
    }

    #[test]
    fn origin_headers_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(br#"{"seq":0,"ts":"","session":"sample","type":"session_start","payload":{"wake_reason":"platform_message"}}"#, |path| {
            let layout = crate::storage::Layout::at(path.parent().unwrap().join("data"));
            crate::storage::atomic::regular_file_tests::relocated(path, &layout.session_events("sample"), || of_session(&layout, "sample").map(|origin| { assert!(origin); }))
        });
    }
}

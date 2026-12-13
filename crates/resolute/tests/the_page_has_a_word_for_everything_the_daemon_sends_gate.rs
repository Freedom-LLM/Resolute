mod common;

use common::reads;
use std::collections::BTreeSet;
use std::path::PathBuf;

fn crate_file(rel: &str) -> String {
    reads::must_read(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel))
}

fn page_file(rel: &str) -> String {
    reads::must_read(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../dashboard/src").join(rel))
}

fn declared_events(schema: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = schema;
    while let Some(at) = rest.find("TypeSchema {") {
        rest = &rest[at + "TypeSchema {".len()..];
        let Some(name_at) = rest.find("name: \"") else { break };
        let tail = &rest[name_at + "name: \"".len()..];
        let end = tail.find('"').expect("an event name closes");
        out.insert(tail[..end].to_string());
    }
    out
}

fn sent_frames(protocol: &str) -> BTreeSet<String> {
    let start = protocol.find("impl ServerMessage {").expect("the daemon has server messages");
    let body = &protocol[start..];
    let end = body.find("pub fn parse(").expect("server messages are parsed after they are written");
    quoted_after(&body[..end], "\"type\": \"")
}

fn quoted_after(text: &str, opener: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = text;
    while let Some(at) = rest.find(opener) {
        rest = &rest[at + opener.len()..];
        let end = rest.find('"').expect("a quoted name closes");
        out.insert(rest[..end].to_string());
    }
    out
}

fn listed(known: &str, name: &str) -> Vec<String> {
    let opener = format!("export const {name}: readonly string[] = [");
    let at = known.find(&opener).unwrap_or_else(|| panic!("the page lists no {name}"));
    let body = &known[at + opener.len()..];
    let end = body.find(']').expect("the list closes");
    body[..end]
        .split(',')
        .map(|item| item.trim().trim_matches('\'').to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

fn unplaced(declared: &BTreeSet<String>, lists: &[Vec<String>]) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut placed: Vec<String> = lists.iter().flatten().cloned().collect();
    placed.sort();
    let twice: Vec<String> = placed.windows(2).filter(|pair| pair[0] == pair[1]).map(|pair| pair[0].clone()).collect();
    let held: BTreeSet<String> = placed.into_iter().collect();
    let missing = declared.difference(&held).cloned().collect();
    let stray = held.difference(declared).cloned().collect();
    (missing, stray, twice)
}

#[test]
fn every_event_the_daemon_declares_is_one_the_page_draws_or_chose_not_to() {
    let declared = declared_events(&crate_file("src/events/schema.rs"));
    assert!(declared.len() > 50, "the schema reading found too few event types to be a reading: {declared:?}");
    let known = page_file("known.ts");
    let drawn = listed(&known, "EVENTS_DRAWN");
    let quiet = listed(&known, "EVENTS_NOT_DRAWN");
    let (missing, stray, twice) = unplaced(&declared, &[drawn.clone(), quiet]);
    assert!(
        missing.is_empty() && stray.is_empty() && twice.is_empty(),
        "the page's list of events is not the daemon's: an event the daemon records that the page \
         has not placed is shown only as one it does not know, an event the page names that the \
         daemon no longer declares is a view for nothing, and one listed twice was decided twice. \
         missing {missing:?}, stray {stray:?}, twice {twice:?}"
    );
    let canvas = page_file("components/Canvas.tsx");
    let undrawn: Vec<&String> = drawn.iter().filter(|name| !canvas.contains(&format!("case '{name}'"))).collect();
    assert!(undrawn.is_empty(), "the page says it draws these and the canvas has no case for them: {undrawn:?}");
}

#[test]
fn every_message_the_daemon_sends_is_one_the_page_knows() {
    let sent = sent_frames(&crate_file("src/daemon/protocol.rs"));
    assert!(sent.len() > 10, "the protocol reading found too few server messages to be a reading: {sent:?}");
    let known = page_file("known.ts");
    let (missing, stray, twice) = unplaced(&sent, &[listed(&known, "FRAMES")]);
    assert!(
        missing.is_empty() && stray.is_empty() && twice.is_empty(),
        "the page's list of the daemon's messages is not the daemon's: missing {missing:?}, stray \
         {stray:?}, twice {twice:?}"
    );
}

#[test]
fn control_a_type_the_page_has_not_placed_is_caught() {
    let declared: BTreeSet<String> = ["one", "two", "three"].iter().map(|s| s.to_string()).collect();
    let (missing, stray, twice) = unplaced(&declared, &[vec!["one".into(), "four".into()], vec!["one".into()]]);
    assert_eq!(missing, vec!["three".to_string(), "two".to_string()]);
    assert_eq!(stray, vec!["four".to_string()]);
    assert_eq!(twice, vec!["one".to_string()]);
}

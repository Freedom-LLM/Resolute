mod common;

#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use common::{FakeProvider, Fixture, Reply};

const LIVE: &str = "crates/resolute/src/session/live.rs";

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

fn body_of(source: &str, signature: &str) -> String {
    let at = source
        .find(signature)
        .unwrap_or_else(|| panic!("`{signature}` is nowhere in this file"));
    let tail = &source[at..];
    let open = tail
        .find('{')
        .unwrap_or_else(|| panic!("`{signature}` opens no body"));
    let mut depth = 0usize;
    for (offset, ch) in tail[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return tail[open..open + offset + 1].to_string();
                }
            }
            _ => {}
        }
    }
    panic!("`{signature}` never closes")
}

#[test]
fn every_place_that_starts_a_session_asks_for_an_identifier_nobody_holds() {
    let live = read(LIVE);
    let mut found = 0usize;
    for signature in ["pub fn start(", "pub fn start_child("] {
        let Some(at) = live.find(signature) else {
            continue;
        };
        found += 1;
        let body = body_of(&live[at..], signature);
        assert!(
            body.contains("an_id_no_session_is_using(layout)"),
            "`{signature}` takes an identifier without asking whether a session \
             already holds it, and the event log APPENDS to a log that is already \
             there, so two sessions would share one transcript:\n{body}"
        );
    }
    assert!(
        found >= 2,
        "the places that start a session were not found, so this gate is asserting \
         nothing"
    );
}

#[test]
fn an_identifier_carries_enough_entropy_to_make_a_collision_unreachable() {
    const { assert!(
        resolute::session::live::ID_BYTES >= 16,
        "an identifier narrower than 16 bytes is narrow enough for a busy daemon to reach a \
         collision in ordinary use"
    ) };
    let minted = resolute::session::live::new_id();
    assert_eq!(
        minted.len(),
        2 + resolute::session::live::ID_BYTES * 2,
        "an identifier does not carry the bytes the product says it does: {minted}"
    );
}

#[test]
fn two_sessions_in_one_home_keep_their_own_transcripts() {
    let fixture = Fixture::new("two-transcripts");
    let provider = FakeProvider::start(vec![
        Reply::text("the first answer"),
        Reply::text("the second answer"),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n",
        provider.base_url(),
    ));
    fixture.cli(&["run", "the first question"]);
    fixture.cli(&["run", "the second question"]);

    let sessions = fixture.home().join("sessions");
    let mut held: Vec<std::path::PathBuf> = std::fs::read_dir(&sessions)
        .unwrap_or_else(|err| panic!("no sessions directory at {}: {err}", sessions.display()))
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    held.sort();
    assert_eq!(
        held.len(),
        2,
        "two runs did not leave two sessions, so one adopted the other's identifier \
         and wrote into its directory: {held:?}"
    );
    for directory in &held {
        let body = reads::absent_or_read(&directory.join("events.jsonl"));
        let asked: Vec<&str> = body
            .lines()
            .filter(|line| line.contains("\"user_msg\""))
            .collect();
        assert_eq!(
            asked.len(),
            1,
            "a session's transcript carries more than the one question put to it, so \
             two identities are interleaved in one log: {directory:?}\n{asked:?}"
        );
    }
}

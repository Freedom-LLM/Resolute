#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

mod common;

use std::path::PathBuf;

use common::{FakeProvider, Fixture, Reply};

fn session_with_a_log(tag: &str) -> (Fixture, PathBuf, String) {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![Reply::text("Noted.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    ));
    let run = fixture.cli(&["run", "say something"]);
    assert!(run.ok, "the session did not run: {}", run.all());

    let sessions = fixture.home().join("sessions");
    let dir = std::fs::read_dir(&sessions)
        .unwrap_or_else(|err| panic!("no sessions directory: {err}"))
        .flatten()
        .map(|e| e.path())
        .find(|p| p.join("events.jsonl").exists())
        .unwrap_or_else(|| panic!("no session was written under {}", sessions.display()));
    let id = dir
        .file_name()
        .and_then(|n| n.to_str())
        .expect("a session id")
        .to_string();
    (fixture, dir, id)
}

fn verify(fixture: &Fixture, id: &str) -> common::Run {
    fixture.cli(&["sessions", "verify", id])
}

#[test]
fn an_untouched_log_verifies_and_says_what_that_does_and_does_not_prove() {
    let (fixture, dir, id) = session_with_a_log("intact");
    assert!(
        dir.join("events.chain").exists(),
        "the session wrote no chain file beside its log"
    );

    let run = verify(&fixture, &id);
    assert!(run.ok, "an untouched log was refused: {}", run.all());
    assert!(run.all().contains("match the chain"), "{}", run.all());
    assert!(run.all().contains("Fingerprint"), "{}", run.all());
    assert!(
        run.all()
            .contains("not proof against whoever owns this machine"),
        "the report oversells what the chain proves: {}",
        run.all()
    );
}

#[test]
fn an_edited_line_makes_verify_fail() {
    let (fixture, dir, id) = session_with_a_log("edited");
    let log = dir.join("events.jsonl");
    let body = std::fs::read_to_string(&log).unwrap();
    let edited = body.replacen("\"seq\":1", "\"seq\":1,\"quiet\":true", 1);
    assert_ne!(edited, body, "the edit did not take");
    std::fs::write(&log, edited).unwrap();

    let run = verify(&fixture, &id);
    assert!(!run.ok, "an edited log verified: {}", run.all());
    assert!(
        run.all().contains("is not the line that was written"),
        "{}",
        run.all()
    );
}

#[test]
fn a_deleted_line_makes_verify_fail() {
    let (fixture, dir, id) = session_with_a_log("deleted");
    let log = dir.join("events.jsonl");
    let body = std::fs::read_to_string(&log).unwrap();
    let kept: Vec<&str> = body
        .lines()
        .enumerate()
        .filter(|(n, _)| *n != 1)
        .map(|(_, l)| l)
        .collect();
    assert!(
        kept.len() + 1 == body.lines().count(),
        "the deletion did not take"
    );
    std::fs::write(&log, format!("{}\n", kept.join("\n"))).unwrap();

    let run = verify(&fixture, &id);
    assert!(!run.ok, "a log with a line removed verified: {}", run.all());
}

#[test]
fn a_truncated_tail_makes_verify_fail_and_says_how_many_are_gone() {
    let (fixture, dir, id) = session_with_a_log("truncated");
    let log = dir.join("events.jsonl");
    let body = std::fs::read_to_string(&log).unwrap();
    let total = body.lines().count();
    assert!(total > 2, "the fixture log is too short to truncate");
    let head: Vec<&str> = body.lines().take(1).collect();
    std::fs::write(&log, format!("{}\n", head.join("\n"))).unwrap();

    let run = verify(&fixture, &id);
    assert!(!run.ok, "a truncated log verified: {}", run.all());
    assert!(run.all().contains("missing from the end"), "{}", run.all());
}

#[test]
fn a_line_appended_by_hand_makes_verify_fail() {
    let (fixture, dir, id) = session_with_a_log("appended");
    let log = dir.join("events.jsonl");
    let mut body = std::fs::read_to_string(&log).unwrap();
    body.push_str("{\"seq\":9999,\"type\":\"user_msg\",\"payload\":{}}\n");
    std::fs::write(&log, body).unwrap();

    let run = verify(&fixture, &id);
    assert!(!run.ok, "a hand-appended line verified: {}", run.all());
    assert!(run.all().contains("no chain entry"), "{}", run.all());
}

#[test]
fn a_log_with_no_chain_file_says_it_cannot_speak_for_it_rather_than_passing() {
    let (fixture, dir, id) = session_with_a_log("unchained");
    std::fs::remove_file(dir.join("events.chain")).unwrap();

    let run = verify(&fixture, &id);
    assert!(
        !run.ok,
        "a log with no chain passed as verified: {}",
        run.all()
    );
    assert!(run.all().contains("no chain"), "{}", run.all());
}

#[test]
fn a_log_removed_from_under_its_chain_is_reported_rather_than_read_as_absent() {
    let (fixture, dir, id) = session_with_a_log("unlinked");
    std::fs::remove_file(dir.join("events.jsonl")).unwrap();
    let run = verify(&fixture, &id);
    assert!(!run.ok, "{}", run.all());
    assert!(run.all().contains("The event log is gone"), "{}", run.all());
    assert!(run.all().contains(&id), "{}", run.all());
}

#[test]
fn two_sessions_at_once_are_refused_rather_than_the_second_going_unread() {
    let (fixture, _dir, id) = session_with_a_log("two-ids");
    let run = fixture.cli(&["sessions", "verify", &id, "s_other1234"]);
    assert!(
        !run.ok,
        "a second session id was accepted and never verified: {}",
        run.all()
    );
    assert!(run.all().contains("One session at a time"), "{}", run.all());
}

#[test]
fn an_unrecognized_flag_is_refused_rather_than_ignored() {
    let (fixture, _dir, id) = session_with_a_log("stray-flag");
    let run = fixture.cli(&["sessions", "verify", "--nonsense", &id]);
    assert!(!run.ok, "{}", run.all());
    assert!(run.all().contains("--nonsense"), "{}", run.all());
}

#[test]
fn a_session_that_does_not_exist_is_named_rather_than_reported_as_intact() {
    let fixture = Fixture::new("missing");
    let run = fixture.cli(&["sessions", "verify", "s_not_a_session"]);
    assert!(!run.ok);
    assert!(run.all().contains("s_not_a_session"), "{}", run.all());
}

#[test]
fn the_command_asks_for_a_session_when_none_is_given() {
    let fixture = Fixture::new("usage");
    let run = fixture.cli(&["sessions", "verify"]);
    assert!(!run.ok);
    assert!(run.all().contains("sessions verify"), "{}", run.all());
}

#[test]
fn no_shipped_copy_calls_an_export_or_a_chain_signed() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut offenders = Vec::new();
    let mut files = Vec::new();
    let mut read = 0;
    for directory in ["src", "assets", "docs"] {
        let at = root.join(directory);
        assert!(
            at.is_dir(),
            "{} ships and the walk cannot find it",
            at.display()
        );
        let before = files.len();
        collect(&at, &mut files);
        assert!(
            files.len() > before,
            "{} ships and the walk found nothing in it",
            at.display()
        );
    }
    for path in files {
        let Some(text) = common::reads::must_read_text(&path) else {
            continue;
        };
        read += 1;
        let shipping = source::strip_test_blocks(&text);
        for (number, line) in shipping.lines().enumerate() {
            let lowered = line.to_lowercase();
            if !(lowered.contains("chain") || lowered.contains("export")) {
                continue;
            }
            if says(&lowered, "signed") || says(&lowered, "tamper-proof") {
                offenders.push(format!(
                    "{}:{}  {}",
                    path.display(),
                    number + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        read > 100,
        "the walk read only {read} files, so it is not reading what ships"
    );
    assert!(
        offenders.is_empty(),
        "a chain is not a signature and the copy must not say it is:\n{}",
        offenders.join("\n")
    );
}

fn says(line: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(at) = line[from..].find(word) {
        let start = from + at;
        let end = start + word.len();
        let before_is_word = start > 0
            && line[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_');
        let after_is_word = line[end..]
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        if !before_is_word && !after_is_word {
            return true;
        }
        from = end;
    }
    false
}

#[test]
fn prepending_events_and_moving_the_header_does_not_verify() {
    let (fixture, dir, id) = session_with_a_log("forged");
    let log = dir.join("events.jsonl");
    let honest = std::fs::read_to_string(&log).unwrap();

    let forged: Vec<String> = (900..905)
        .map(|seq| format!("{{\"seq\":{seq},\"type\":\"user_msg\",\"payload\":{{}}}}"))
        .chain(honest.lines().map(str::to_string))
        .collect();
    std::fs::write(&log, format!("{}\n", forged.join("\n"))).unwrap();

    let chain_path = dir.join("events.chain");
    let chain = std::fs::read_to_string(&chain_path).unwrap();
    let links: Vec<&str> = chain.lines().skip(1).collect();
    std::fs::write(&chain_path, format!("start 5\n{}\n", links.join("\n"))).unwrap();

    let run = verify(&fixture, &id);
    assert!(
        !run.ok,
        "five forged events and a moved header verified: {}",
        run.all()
    );
    assert!(run.all().contains("does not follow"), "{}", run.all());
}

#[test]
fn moving_the_header_changes_the_anchor_every_link_hangs_from() {
    use resolute::events::chain::anchor;
    assert_ne!(
        anchor(0),
        anchor(5),
        "the anchor the chain hangs from does not depend on where it starts"
    );
    assert_eq!(anchor(3), anchor(3));
}

#[test]
fn a_chain_file_blanked_to_its_header_does_not_pass_a_tampered_log() {
    let (fixture, dir, id) = session_with_a_log("blanked");
    let log = dir.join("events.jsonl");
    let body = std::fs::read_to_string(&log).unwrap();
    std::fs::write(
        &log,
        body.replacen("\"seq\":1", "\"seq\":1,\"quiet\":true", 1),
    )
    .unwrap();
    std::fs::write(dir.join("events.chain"), "start 3\n").unwrap();

    let run = verify(&fixture, &id);
    assert!(
        !run.ok,
        "a chain covering nothing reported a tampered log as verified: {}",
        run.all()
    );
    assert!(run.all().contains("covers no events"), "{}", run.all());
}

#[test]
fn the_copy_walk_reports_the_word_it_looks_for_and_ignores_the_ones_it_does_not() {
    assert!(says("this export is signed.", "signed"));
    assert!(says("signed", "signed"));
    assert!(says("(signed)", "signed"));
    assert!(!says("an unsigned integer", "signed"));
    assert!(!says("the assigned agent", "signed"));
    assert!(!says("as designed", "signed"));
    assert!(says("a tamper-proof chain", "tamper-proof"));
}

#[test]
fn a_reader_that_already_holds_the_log_verifies_from_what_it_holds() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for (relative, reader) in [
        ("src/chronicle/read.rs", "pub fn run("),
        ("src/chronicle/export.rs", "fn build_within"),
    ] {
        let path = root.join(relative);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("{relative} cannot be read: {err}"));
        let product = source::strip_test_blocks(&text);
        assert!(
            product.contains(reader),
            "{relative} no longer holds {reader}, the reader this gate is aimed at"
        );
        assert!(
            product.contains("chain::verify_index("),
            "{relative} does not verify from the scan it already holds"
        );
        assert!(
            !product.contains("chain::verify("),
            "{relative} names chain::verify, which reads the event log for itself. \
             A reader that already scans the log takes chain::verify_index so that \
             one pass serves both."
        );
    }
}

fn collect(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    for entry in common::reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else {
            out.push(path);
        }
    }
}

#[test]
fn nothing_that_already_scans_the_log_reads_it_a_second_time_to_verify_it() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&root, &mut files);
    assert!(
        files.len() > 50,
        "the walk found {} source file(s), which cannot be right",
        files.len()
    );

    let permitted = ["cli/sessions_cmd.rs", "cli/agent.rs"];
    let mut reading_twice = Vec::new();
    for path in &files {
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|err| panic!("{} cannot be read: {err}", path.display()));
        let product = source::strip_test_blocks(&text);
        if !product.contains("chain::verify(") {
            continue;
        }
        let relative = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        if permitted.contains(&relative.as_str()) {
            continue;
        }
        reading_twice.push(relative);
    }
    assert!(
        reading_twice.is_empty(),
        "these read the event log a second time to verify it: {reading_twice:?}. A \
         reader that already scans the log takes chain::verify_index so that one pass \
         serves both. The one that is permitted verifies the log and nothing else."
    );

    for named in permitted {
        let path = root.join(named);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("{named} cannot be read: {err}"));
        assert!(
            text.contains("chain::verify("),
            "{named} is permitted to read the log twice and no longer does, so this \
             walk is excusing something that is not there"
        );
    }
}

fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else if path.extension().is_some_and(|found| found == "rs") {
            out.push(path);
        }
    }
}

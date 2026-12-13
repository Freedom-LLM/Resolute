#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

const REDACTION: &str = "crates/resolute/src/sandbox/redaction.rs";
const LOG: &str = "crates/resolute/src/events/log.rs";
const LIVE: &str = "crates/resolute/src/session/live.rs";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    reads::must_read(&repository_root().join(rel))
}

fn body_of(source: &str, named: &str, what: &str) -> String {
    let at = source
        .find(named)
        .unwrap_or_else(|| panic!("`{what}` carries no `{named}`"));
    let tail = &source[at..];
    let opens = tail
        .find('{')
        .unwrap_or_else(|| panic!("`{named}` in `{what}` never opens"));
    let mut depth = 0i32;
    for (index, ch) in tail[opens..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return tail[..=opens + index].to_string();
                }
            }
            _ => {}
        }
    }
    panic!("`{named}` in `{what}` never closes")
}

fn signature_of(source: &str, named: &str, what: &str) -> String {
    let at = source
        .find(named)
        .unwrap_or_else(|| panic!("`{what}` carries no `{named}`"));
    let tail = &source[at..];
    let opens = tail
        .find('(')
        .unwrap_or_else(|| panic!("`{named}` in `{what}` takes nothing"));
    let mut depth = 0i32;
    for (index, ch) in tail[opens..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return tail[..=opens + index].to_string();
                }
            }
            _ => {}
        }
    }
    panic!("`{named}` in `{what}` never closes what it takes")
}

fn one_line(source: &str) -> String {
    source.split_whitespace().collect::<Vec<&str>>().join(" ")
}

#[test]
fn what_is_redacted_does_not_turn_on_which_field_or_which_kind_of_event() {
    let source = source::strip_test_blocks(&read(REDACTION));
    let taken = one_line(&signature_of(&source, "pub fn redact_payload(", REDACTION));
    assert_eq!(
        taken, "pub fn redact_payload(redactor: &Redactor, payload: &mut Map<String, Value>)",
        "the pass over a payload is told something beyond the payload itself, so what \
         it redacts can turn on which kind of event it is while the pass that checks \
         the written line reads every field of every event"
    );
    let pass = one_line(&body_of(&source, "pub fn redact_payload(", REDACTION));
    assert!(
        pass.contains("let held: Vec<String> = payload.keys().cloned().collect();"),
        "the pass over a payload does not walk every field it carries:\n{pass}"
    );
    assert_eq!(
        pass.matches("for ").count(),
        1,
        "the pass walks the fields more than once, so one of the walks can be over \
         fewer of them than the check reads:\n{pass}"
    );
}

#[test]
fn the_pass_that_redacts_covers_what_the_pass_that_checks_reads() {
    let source = source::strip_test_blocks(&read(REDACTION));
    let event = body_of(&source, "pub fn redact_event(", REDACTION);
    assert!(
        event.contains("redact_payload(redactor, &mut event.payload)"),
        "what an event carries is not redacted before the line is checked:\n{event}"
    );
    assert!(
        event.contains("event.context.model_id.take()"),
        "the model an event names is written outside the payload and is never read \
         to be redacted, so a secret whose text appears in it throws the event \
         away:\n{event}"
    );
    assert!(
        event.contains("event.context.model_id = Some(clean)"),
        "the model an event names is read and the redacted form is not put \
         back:\n{event}"
    );
}

#[test]
fn an_event_carrying_a_secret_is_written_with_the_secret_taken_out_of_it() {
    use resolute::events::Event;
    use resolute::events::log::EventLog;

    let root = resolute::storage::scratch::root().join(format!(
        "resolute-redacted-append-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let layout = resolute::storage::Layout::at(&root);
    std::fs::create_dir_all(layout.session_cache("s_redacted")).expect("a session directory");

    const SECRET: &str = "tk-or-v1-appended-6613";
    const DECOY: &str = "kept-in-the-clear-4417";
    let mut log = EventLog::open(
        &layout,
        "s_redacted",
        resolute::storage::perms::Policy::default(),
        1 << 20,
    )
    .expect("a log");
    log.set_redactor(
        resolute::sandbox::redaction::Redactor::new().with_known("model.api_key", SECRET),
    );

    let mut payload = serde_json::Map::new();
    payload.insert(
        "content".to_string(),
        serde_json::Value::from(format!("the key is {SECRET} and {DECOY} is not")),
    );
    let event = Event::new(0, "2026-01-01T00:00:00Z", "s_redacted", "user_msg", payload);
    let written = log
        .append(event)
        .expect("an event carrying a secret was thrown away instead of written with \
                 the secret taken out of it, which is what happens when the line is \
                 composed before the redaction runs");

    let on_disk = std::fs::read_to_string(layout.session_events("s_redacted")).expect("the log");
    let _ = std::fs::remove_dir_all(&root);

    assert!(
        on_disk.contains(DECOY),
        "the control failed: the decoy is not in the log either, so the absence of \
         the secret says nothing:\n{on_disk}"
    );
    assert!(
        !on_disk.contains(SECRET),
        "the secret reached the log on disk:\n{on_disk}"
    );
    assert!(
        !serde_json::to_string(&written.payload)
            .unwrap_or_default()
            .contains(SECRET),
        "the event handed back to the caller still carries the secret, so whatever \
         reads it next writes it somewhere else"
    );
}

#[test]
fn the_log_redacts_the_event_before_it_checks_the_line_it_writes() {
    let source = source::strip_test_blocks(&read(LOG));
    let appended = body_of(&source, "pub fn append(", LOG);
    let at_redact = appended
        .find("redaction::redact_event(&self.redactor, &mut event)")
        .expect("the log writes an event without taking the secrets out of it first");
    let at_compose = appended
        .find("let composed = event.to_json();")
        .expect("the log composes no line");
    let at_verify = appended
        .find("redaction::verify_line(&self.redactor, &composed)")
        .expect("the log checks no line");
    assert!(
        at_redact < at_compose && at_compose < at_verify,
        "the line the log checks is composed before the secrets are taken out, so \
         every event with one in it is thrown away"
    );
}

#[test]
fn a_session_knows_what_to_keep_out_of_its_log_before_it_writes_the_first_line() {
    let source = source::strip_test_blocks(&read(LIVE));
    let started = body_of(&source, "pub fn start(", LIVE);
    let at_seed = started
        .find("session.set_redactor(seeded_redactor(cfg));")
        .expect("a session is opened without being told what to keep out of its log");
    let at_first = started
        .find("session.record(\"session_start\"")
        .expect("a session writes no opening event");
    assert!(
        at_seed < at_first,
        "a session writes the first line of its log before it knows what to keep \
         out of it, so the one event that names the project and the model is the \
         one event a secret can reach in the clear"
    );
    let seeded = body_of(&source, "pub fn seeded_redactor(", LIVE);
    assert!(
        seeded.contains("allow_from_config(config)") && seeded.contains("seed_from_config"),
        "what a session keeps out of its log is not taken from its \
         configuration:\n{seeded}"
    );
}

#[test]
fn what_opens_a_session_for_an_operator_hands_it_a_configuration() {
    for (file, opener) in [
        ("crates/resolute/src/cli/agent.rs", "cfg.as_ref(),"),
        ("crates/resolute/src/cli/team_cmd.rs", "held.as_ref(),"),
    ] {
        let source = source::strip_test_blocks(&read(file));
        let mut from = 0;
        let mut seeded = 0;
        let mut opened = 0;
        while let Some(found) = source[from..].find("LiveSession::start(") {
            let at = from + found;
            let opens = at + "LiveSession::start(".len() - 1;
            from = opens + 1;
            opened += 1;
            let mut depth = 0i32;
            let mut closes = opens;
            for (index, ch) in source[opens..].char_indices() {
                match ch {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            closes = opens + index;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let last = source[opens + 1..closes]
                .trim_end()
                .trim_end_matches(',')
                .rsplit(',')
                .next()
                .unwrap_or_default()
                .trim()
                .to_string();
            if last == opener.trim_end_matches(',') {
                seeded += 1;
            }
        }
        assert!(
            opened > 0,
            "`{file}` opens no session outside its own tests, so nothing is measured"
        );
        assert_eq!(
            seeded, opened,
            "`{file}` opens {opened} session(s) and hands a configuration to \
             {seeded} of them, so a session starts without knowing what to keep out \
             of its log"
        );
    }
}

#[test]
fn control_a_walk_over_a_pass_that_takes_a_kind_and_lists_its_fields_finds_it() {
    let named = "pub fn redact_payload(redactor: &Redactor, kind: &str, payload: &mut Map<String, Value>) {\n    for field in listed_fields(kind) {}\n}\n";
    let pass = body_of(named, "pub fn redact_payload(", "a pass");
    assert!(
        !one_line(&pass).contains("payload.keys().cloned().collect()"),
        "the walk reports a pass over every field where there is none"
    );
    assert!(
        pass.contains("listed_fields(kind)"),
        "the walk cannot read the pass it is pointed at: {pass}"
    );
    let taken = signature_of(named, "pub fn redact_payload(", "a pass");
    assert!(
        taken.contains("kind: &str"),
        "the walk cannot see what a pass is told beyond the payload: {taken}"
    );
    let shipped = "#[cfg(test)]\nfn a() { one() }\nfn ships() { LiveSession::start(cfg.as_ref()) }\n#[cfg(test)]\nmod t { fn b() { LiveSession::start(None) } }\n";
    let held = source::strip_test_blocks(shipped);
    assert!(
        held.contains("cfg.as_ref()"),
        "the walk loses the shipping code that sits below something carrying a test \
         attribute, so a file read that way looks empty and reports clean: {held}"
    );
    assert!(
        !held.contains("LiveSession::start(None)"),
        "the walk reads a file's own tests as though they shipped: {held}"
    );
    assert_eq!(
        one_line("a\n   b\t c"),
        "a b c",
        "the walk reads the source as written, so any change to how it is wrapped \
         moves the gate"
    );
}

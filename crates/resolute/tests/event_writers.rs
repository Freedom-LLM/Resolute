#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use std::path::{Path, PathBuf};

fn src_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn declared_types() -> Vec<String> {
    let schema = std::fs::read_to_string(src_root().join("events/schema.rs"))
        .expect("the schema module is where the registry lives");
    let mut out = Vec::new();
    let mut lines = schema.lines().peekable();
    while let Some(line) = lines.next() {
        let Some(name) = line.trim().strip_prefix("name: \"") else {
            continue;
        };
        let Some(name) = name.split('"').next() else {
            continue;
        };
        if lines
            .peek()
            .is_some_and(|next| next.trim().starts_with("category:"))
        {
            out.push(name.to_string());
        }
    }
    assert!(
        out.len() > 50,
        "the registry parser found only {} types, so it has stopped matching the source",
        out.len()
    );
    out
}

fn product_sources() -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<String>) {
        for item in reads::absent_or_list(dir) {
            let path = item.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = reads::must_read(&path);
                out.push(source::strip_test_blocks(&text));
            }
        }
    }
    let mut out = Vec::new();
    walk(&src_root(), &mut out);
    out
}

fn record_call_sites(source: &str) -> Vec<usize> {
    let bytes = source.as_bytes();
    let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut out = Vec::new();
    for (at, _) in source.match_indices("record") {
        if at > 0 && is_ident(bytes[at - 1]) {
            continue;
        }
        let mut end = at + "record".len();
        while end < bytes.len() && is_ident(bytes[end]) {
            end += 1;
        }
        if bytes.get(end) == Some(&b'(') {
            out.push(end + 1);
        }
    }
    out
}

fn call_arguments(source: &str, after: usize) -> Vec<&str> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut depth = 0usize;
    let mut generic = 0usize;
    let mut start = after;
    let mut at = after;
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                let raw = source[..at].ends_with('r')
                    || source[..at].trim_end_matches('#').ends_with('r');
                let hashes = source[..at].len() - source[..at].trim_end_matches('#').len();
                at += 1;
                if raw {
                    let close = format!("\"{}", "#".repeat(hashes));
                    match source[at..].find(&close) {
                        Some(offset) => at += offset + close.len() - 1,
                        None => return out,
                    }
                } else {
                    while at < bytes.len() && bytes[at] != b'"' {
                        at += if bytes[at] == b'\\' { 2 } else { 1 };
                    }
                }
            }
            b'\'' => {
                if let Some(offset) = bytes[at + 1..].iter().take(4).position(|c| *c == b'\'') {
                    at += offset + 1;
                }
            }
            b'<' if at > 0 && (is_ident(bytes[at - 1]) || bytes[at - 1] == b':') => generic += 1,
            b'>' if generic > 0 && bytes[at - 1] != b'=' && bytes[at - 1] != b'-' => {
                generic -= 1;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' if depth == 0 => {
                out.push(&source[start..at]);
                return out;
            }
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 && generic == 0 => {
                out.push(&source[start..at]);
                start = at + 1;
            }
            b';' if depth == 0 => {
                out.push(&source[start..at]);
                return out;
            }
            _ => {}
        }
        at += 1;
    }
    out
}

fn string_constants(sources: &[String]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for source in sources {
        for line in source.lines() {
            let line = line.trim();
            let Some(rest) = line
                .strip_prefix("pub const ")
                .or(line.strip_prefix("const "))
            else {
                continue;
            };
            let Some((name, tail)) = rest.split_once(':') else {
                continue;
            };
            let Some(value) = tail
                .trim()
                .strip_prefix("&str = \"")
                .and_then(|v| v.split_once("\";"))
                .map(|(value, _)| value)
            else {
                continue;
            };
            let name = name.trim();
            if !name.is_empty() && !value.contains('\\') {
                out.push((name.to_string(), value.to_string()));
            }
        }
    }
    out
}

fn has_writer(event_type: &str, sources: &[String]) -> bool {
    has_writer_with(event_type, sources, &string_constants(sources))
}

fn has_writer_with(event_type: &str, sources: &[String], constants: &[(String, String)]) -> bool {
    let quoted = format!("\"{event_type}\"");
    let named: Vec<&str> = constants
        .iter()
        .filter(|(_, value)| value.as_str() == event_type)
        .map(|(name, _)| name.as_str())
        .collect();

    sources.iter().any(|source| {
        if record_call_sites(source).into_iter().any(|after| {
            call_arguments(source, after).into_iter().any(|raw| {
                let argument = raw.trim().trim_start_matches('&').trim();
                argument == quoted
                    || named
                        .iter()
                        .any(|name| argument == *name || argument.ends_with(&format!("::{name}")))
            })
        }) {
            return true;
        }
        source.match_indices("Event::new(").any(|(at, _)| {
            let window = &source[at..source.len().min(at + 240)];
            window.contains(&quoted) || named.iter().any(|name| names_it(window, name))
        })
    })
}

fn names_it(window: &str, name: &str) -> bool {
    let bytes = window.as_bytes();
    let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    window.match_indices(name).any(|(at, _)| {
        let joined_before = at > 0 && is_ident(bytes[at - 1]);
        let joined_after = bytes.get(at + name.len()).is_some_and(|c| is_ident(*c));
        !joined_before && !joined_after
    })
}

#[test]
fn a_constant_is_recognized_only_where_it_stands_as_a_whole_name() {
    let name = "RECORD_EXPORTED_EVENT";
    for window in [
        "Event::new(0, ts, id, RECORD_EXPORTED_EVENT, payload)",
        "Event::new(0, ts, id, crate::chronicle::export::RECORD_EXPORTED_EVENT, payload)",
        "Event::new(0, ts, id, export::RECORD_EXPORTED_EVENT,payload)",
    ] {
        assert!(names_it(window, name), "not seen in {window:?}");
    }
    for window in [
        "Event::new(0, ts, id, X_RECORD_EXPORTED_EVENT, payload)",
        "Event::new(0, ts, id, RECORD_EXPORTED_EVENT_V2, payload)",
        "Event::new(0, ts, id, RECORD_EXPORTED_EVENTS, payload)",
        "Event::new(0, ts, id, OTHER, payload)",
    ] {
        assert!(!names_it(window, name), "wrongly seen in {window:?}");
    }
}

#[test]
fn an_argument_list_is_split_at_its_own_commas_and_not_inside_anything() {
    let cases: &[(&str, &[&str])] = &[
        ("record(EVENT, payload)", &["EVENT", " payload"]),
        (
            "record_at(ts, EVENT, payload); next()",
            &["ts", " EVENT", " payload"],
        ),
        ("record(build(a, b), EVENT)more", &["build(a, b)", " EVENT"]),
        ("record(\"a, b\", EVENT)", &["\"a, b\"", " EVENT"]),
        ("record(',', EVENT)", &["','", " EVENT"]),
        ("record('\\'', EVENT)", &["'\\''", " EVENT"]),
        (
            "record(Map::from([(\"k\", v)]), EVENT)",
            &["Map::from([(\"k\", v)])", " EVENT"],
        ),
        (
            "record(p as Map<String, Value>, EVENT)",
            &["p as Map<String, Value>", " EVENT"],
        ),
        (
            "record(match x { A => 1, B => 2 }, EVENT)",
            &["match x { A => 1, B => 2 }", " EVENT"],
        ),
        (
            "record(pick(a > b, EVENT_ONE), EVENT)",
            &["pick(a > b, EVENT_ONE)", " EVENT"],
        ),
        (
            "record(f(x.len() > 0), EVENT)",
            &["f(x.len() > 0)", " EVENT"],
        ),
        ("record(a > b, EVENT)", &["a > b", " EVENT"]),
        (
            "record(|a| -> u8 { f(a, b) }, EVENT)",
            &["|a| -> u8 { f(a, b) }", " EVENT"],
        ),
        ("record(r\"a\\\", EVENT_ONE)", &["r\"a\\\"", " EVENT_ONE"]),
        (
            "record(r#\"a \"b\", c\"#, EVENT)",
            &["r#\"a \"b\", c\"#", " EVENT"],
        ),
    ];
    for (source, want) in cases {
        let after = source.find('(').expect("the fixture is a call") + 1;
        assert_eq!(
            call_arguments(source, after),
            *want,
            "split wrongly: {source:?}"
        );
    }
    assert_eq!(
        call_arguments("record(EVENT, payload; let x = (a, b);", 7),
        vec!["EVENT", " payload"],
        "an unterminated call ran past its own statement and swallowed the next one"
    );
}

#[test]
fn the_type_must_be_the_argument_and_not_merely_appear_inside_one() {
    let named = "\
        const NAMED_EVENT: &str = \"session_start\";\n\
        fn a(&mut self) { let _ = self.record(&NAMED_EVENT, p); }\n";
    assert!(
        has_writer("session_start", &[named.to_string()]),
        "a writer passing the constant by reference was not found"
    );

    for mentioned in [
        "fn a(&mut self) { let _ = self.record(pick(NAMED_EVENT, other), p); }",
        "fn a(&mut self) { let _ = self.record(pick(a > b, NAMED_EVENT), p); }",
        "fn a(&mut self) { let _ = self.record(Map::<K, NAMED_EVENT>::new(), p); }",
    ] {
        let source = format!("const NAMED_EVENT: &str = \"session_start\";\n{mentioned}\n");
        assert!(
            !has_writer("session_start", &[source]),
            "a constant mentioned inside an argument counted as the type being \
             written: {mentioned}"
        );
    }

    let past_a_comparison = "\
        const NAMED_EVENT: &str = \"session_start\";\n\
        fn a(&mut self) { let _ = self.record(f(x.len() > 0), NAMED_EVENT); }\n";
    assert!(
        has_writer("session_start", &[past_a_comparison.to_string()]),
        "a comparison in an earlier argument closed a bracket it never opened, so the \
         type after it was never reached"
    );
}

#[test]
fn a_writer_is_found_wherever_the_event_type_sits_in_the_call() {
    let source = "\
        fn a(&mut self) { let _ = self.record(\"task_completed\", p); }\n\
        fn b(&mut self) { let _ = self.record_at(ts, \"agent_message\", p); }\n";
    let sources = vec![source.to_string()];
    assert!(
        has_writer("task_completed", &sources),
        "the type in the first argument was not found"
    );
    assert!(
        has_writer("agent_message", &sources),
        "a writer that supplies the timestamp puts the type in the second argument, and \
         a gate that only reads the first reports the type as never written"
    );
    assert!(!has_writer("session_start", &sources));
}

#[test]
fn every_event_type_is_written() {
    let sources = product_sources();
    let unaccounted: Vec<String> = declared_types()
        .into_iter()
        .filter(|t| !has_writer(t, &sources))
        .collect();

    assert!(
        unaccounted.is_empty(),
        "these event types are declared and nothing in the product writes one:\n  {}",
        unaccounted.join("\n  ")
    );
}

#[test]
fn the_types_most_often_rewired_still_have_their_writers() {
    let sources = product_sources();
    for event_type in [
        "tool_call",
        "perm_request",
        "perm_grant",
        "tool_budget_exceeded",
        "memory_accessed",
        "file_restored",
    ] {
        assert!(
            has_writer(event_type, &sources),
            "`{event_type}` lost its writer again"
        );
    }
}

#[test]
fn a_writer_that_names_its_event_through_a_constant_is_found() {
    let sources = product_sources();
    let constants = string_constants(&sources);
    assert!(
        constants
            .iter()
            .any(|(name, value)| name == "PROGRESS_EVENT" && value == "mcp_progress"),
        "the constant scanner stopped resolving `PROGRESS_EVENT`"
    );
    let collided = vec![
        String::from("pub const EVENT: &str = \"alpha_event\";\n"),
        String::from("pub const EVENT: &str = \"beta_event\";\n"),
    ];
    let both = string_constants(&collided);
    for value in ["alpha_event", "beta_event"] {
        assert!(
            both.iter()
                .any(|(name, held)| name == "EVENT" && held == value),
            "a name declared twice lost `{value}`, so a writer using it is invisible"
        );
    }

    for event_type in ["mcp_progress", "mcp_log"] {
        assert!(
            has_writer_with(event_type, &sources, &constants),
            "`{event_type}`'s writer is invisible to this gate again"
        );
        assert!(
            !has_writer_with(event_type, &sources, &[]),
            "`{event_type}` is found without resolving any constant, so the check \
             above proves nothing about the constant path"
        );
    }
}

#[test]
fn every_logging_method_on_a_session_is_a_shape_this_gate_matches() {
    let live = std::fs::read_to_string(src_root().join("session/live.rs"))
        .expect("LiveSession is where a session's logging methods live");
    let mut found = Vec::new();
    for line in live.lines() {
        let Some(name) = line.trim().strip_prefix("pub fn record") else {
            continue;
        };
        let name: String = format!(
            "record{}",
            name.chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect::<String>()
        );
        let call = format!("session.{name}(\"probe\", payload)");
        assert!(
            record_call_sites(&call)
                .into_iter()
                .any(|after| call[after..].trim_start().starts_with("\"probe\"")),
            "`LiveSession::{name}` is a way to write an event and this gate cannot \
             see a call to it — every event logged through it would read as unwritten"
        );
        found.push(name);
    }
    assert!(
        found.contains(&"record".to_string()) && found.contains(&"record_classified".to_string()),
        "the two known logging methods were not found, so this test has stopped \
         matching the source: {found:?}"
    );
}

#[test]
fn a_function_whose_name_merely_ends_in_record_is_not_a_writer() {
    let sources = vec![String::from("let _ = prerecord(\"tool_call\", payload);\n")];
    assert!(
        !has_writer("tool_call", &sources),
        "an unrelated function taking the same string counted as a writer"
    );
    let real = vec![String::from(
        "let _ = session.record(\"tool_call\", payload);\n",
    )];
    assert!(has_writer("tool_call", &real));

    let future = vec![String::from(
        "let _ = session.record_with_agent(\"tool_call\", payload);\n",
    )];
    assert!(
        has_writer("tool_call", &future),
        "a new `record_*` helper is invisible to this walk"
    );
}

#[test]
fn every_carried_event_type_has_a_literal_writer() {
    let sources = product_sources();
    assert!(
        !resolute::tools::canary::EVENTS.is_empty(),
        "the Canary tool declares no events, so this gate checks nothing"
    );
    for event_type in resolute::tools::canary::EVENTS {
        assert!(
            has_writer(event_type, &sources),
            "the Canary tool produces `{event_type}` and no session writer names it at a \
             `record` call; it would be built, validated, rejected and dropped"
        );
    }
}

#[test]
fn every_event_required_to_carry_a_reason_shows_it_in_the_session_log() {
    let carrying: Vec<&str> = resolute::events::EVENT_TYPES
        .iter()
        .filter(|schema| {
            schema
                .fields
                .iter()
                .any(|field| field.required && matches!(field.name, "message" | "reason"))
        })
        .map(|schema| schema.name)
        .collect();
    assert!(
        carrying.len() >= 8,
        "only {} event type(s) are required to carry a reason, so this walk is \
         aimed at almost nothing: {carrying:?}",
        carrying.len()
    );

    let mut silent = Vec::new();
    for named in &carrying {
        let schema = resolute::events::lookup(named).expect("the type it was read from");
        let field = schema
            .fields
            .iter()
            .find(|field| field.required && matches!(field.name, "message" | "reason"))
            .expect("the field it was chosen for");
        let mut payload = serde_json::Map::new();
        payload.insert(
            field.name.to_string(),
            serde_json::json!("the reason it happened"),
        );
        let event = resolute::events::Event::new(
            7,
            resolute::events::clock::iso8601(1_577_923_200),
            "s_probe".to_string(),
            *named,
            payload,
        );
        let drawn = resolute::cli::sessions_cmd::render(&event);
        if !drawn.contains("the reason it happened") {
            silent.push(format!("{named} ({})", field.name));
        }
    }
    assert!(
        silent.is_empty(),
        "the log an operator reads draws these with an empty detail, so the reason \
         the event records is reachable only through --raw: {silent:?}"
    );
}

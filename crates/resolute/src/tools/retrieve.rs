use crate::context::staleness;
use crate::events::Event;

use serde_json::{Map, Value, json};

#[derive(Debug)]
pub struct Retrieved {
    pub result: Map<String, Value>,
    pub verdict: staleness::Verdict,
    pub superseding_write_seq: Option<u64>,
    pub rerun: Option<(String, Map<String, Value>)>,
    pub expired_label: Option<String>,
    pub release: Option<u64>,
}

pub fn released_result(out: &mut Map<String, Value>, bytes: usize, tokens_freed: u32) {
    out.insert("released".into(), json!(true));
    out.insert("total_bytes".into(), json!(bytes));
    out.insert("tokens_freed".into(), json!(tokens_freed));
}

pub const DEFAULT_SPAN_LINES: usize = 200;

pub const MAX_MATCHES: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub span_lines: usize,
    pub max_matches: usize,
    pub on_disk: Option<std::path::PathBuf>,
}

impl Default for Bounds {
    fn default() -> Bounds {
        Bounds {
            span_lines: DEFAULT_SPAN_LINES,
            max_matches: MAX_MATCHES,
            on_disk: None,
        }
    }
}

impl Bounds {
    pub fn in_dir(cwd: &std::path::Path) -> Bounds {
        let Ok(config) = crate::config::held::for_the_session(cwd) else {
            return Bounds { on_disk: Some(cwd.to_path_buf()), ..Bounds::default() };
        };
        let read = |key: &str, fallback: usize| -> usize {
            config
                .get(key)
                .and_then(|entry| entry.node.as_integer())
                .filter(|n| *n > 0)
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(fallback)
        };
        Bounds {
            span_lines: read("limits.retrieve_span_lines", DEFAULT_SPAN_LINES),
            max_matches: read("limits.retrieve_max_matches", MAX_MATCHES),
            on_disk: Some(cwd.to_path_buf()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Full,
    Outline,
    Search,
    Span,
    Release,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Full => "full",
            Mode::Outline => "outline",
            Mode::Search => "search",
            Mode::Span => "span",
            Mode::Release => "release",
        }
    }

    fn parse(raw: &str) -> Result<Mode, String> {
        match raw {
            "full" => Ok(Mode::Full),
            "outline" => Ok(Mode::Outline),
            "search" => Ok(Mode::Search),
            "span" => Ok(Mode::Span),
            "release" => Ok(Mode::Release),
            other => Err(format!(
                "Retrieve: `{other}` is not a mode. Use `full` for the whole \
                 event, `outline` for its structure, `search` with a `query`, \
                 `span` with `from_line` to read through it, or `release` to put \
                 it down when you are finished with it."
            )),
        }
    }
}

pub fn run(
    events: &[Event],
    args: &Map<String, Value>,
    resolve: &dyn Fn(&Event) -> Result<Option<String>, String>,
    bounds: Bounds,
) -> Result<Retrieved, String> {
    let seq = args
        .get("seq")
        .and_then(Value::as_u64)
        .ok_or("Retrieve: `seq` is required and must be a sequence number.")?;
    let mode = match args.get("mode").and_then(Value::as_str) {
        Some(raw) => Mode::parse(raw)?,
        None => Mode::Full,
    };

    let event = events
        .iter()
        .find(|e| e.seq == seq)
        .ok_or_else(|| match events.last() {
            Some(last) => format!(
                "Retrieve: no event at seq {seq}. This session runs 0 to {}.",
                last.seq
            ),
            None => format!("Retrieve: no event at seq {seq}; the log is empty."),
        })?;

    let ledger = staleness::ledger_from(events);

    let tool = tool_name(event).unwrap_or("");
    let target = retrieved_target(events, event);

    let superseding = target.as_ref().and_then(|target| {
        ledger
            .superseding(target, seq, staleness::match_mode(tool))
            .map(|write| write.seq)
    });
    let mut verdict = match &target {
        Some(target) if staleness::has_write_target(tool) => staleness::retrieve(
            tool,
            target,
            seq,
            &ledger,
            staleness::re_runnable_call(event),
            staleness::grant_still_holds(events, event),
        ),
        _ => staleness::Verdict::Current,
    };

    let mut out = Map::new();
    let mut rendered: Value = serde_json::from_str(&event.to_json())
        .map_err(|e| format!("Retrieve: event {seq} is not readable: {e}"))?;
    let body = if mode == Mode::Release {
        None
    } else {
        resolve(event).map_err(|why| {
            format!(
                "Retrieve: the document from event {seq} is no longer stored. {why} \
                 The event itself is still in the log - retrieve it with \
                 `mode` omitted to see what the call was."
            )
        })?
    };
    if mode == Mode::Full
        && let Some(body) = &body
    {
        restore_spilled(&mut rendered, event, body);
    }
    out.insert("mode".into(), json!(mode.as_str()));

    let changed_on_disk = match (&verdict, &target, bounds.on_disk.as_deref()) {
        (staleness::Verdict::Current, Some(target), Some(dir)) if tool == "Read" => {
            what_the_read_hashed(event, body.as_deref()).and_then(|was| {
                match what_it_holds_now(dir, target) {
                    Ok(now) => (now != was).then(|| (target.clone(), Ok(true))),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => Some((target.clone(), Ok(false))),
                    Err(err) => Some((target.clone(), Err(err.to_string()))),
                }
            })
        }
        _ => None,
    };
    if let Some((target, still_there)) = &changed_on_disk {
        let re_runnable = staleness::re_runnable_call(event) && still_there == &Ok(true);
        verdict = match re_runnable && staleness::grant_still_holds(events, event) {
            true => staleness::Verdict::FreshRerun,
            false => staleness::Verdict::StaleLabeled {
                label: match still_there {
                    Err(why) => format!(
                        "[STALE: file {target} could not be read to check it against this read \
                         ({why}); what it holds now is not known, and Read says why]"
                    ),
                    Ok(true) => format!(
                        "[STALE: file {target} changed on disk since this read, by something \
                         other than this session's logged writes; Read it again for what it \
                         holds now]"
                    ),
                    Ok(false) => format!(
                        "[STALE: file {target} is gone from disk since this read, removed by \
                         something other than this session's logged writes]"
                    ),
                },
            },
        };
        out.insert("changed_on_disk".into(), json!(true));
    }

    let document = body.or_else(|| inline_body(event));
    if mode == Mode::Release {
        elide_body(
            &mut rendered,
            event,
            seq,
            crate::context::manager::result_bytes(event),
        );
    } else if mode != Mode::Full {
        let Some(document) = document.as_deref() else {
            return Err(format!(
                "Retrieve: event {seq} has no body to {}. It is a `{}` event, \
                 which records what happened rather than content. Retrieve it \
                 with `mode` omitted to see the event itself.",
                mode.as_str(),
                event.event_type
            ));
        };
        let document = crate::context::card::document(document);
        apply_mode(&mut out, mode, args, &document, events, seq, &bounds)?;
        elide_body(&mut rendered, event, seq, document.len());
    }
    out.insert("event".into(), rendered);

    let staleness_verdict = match (&verdict, superseding) {
        (staleness::Verdict::Current, _) => "fresh",
        (staleness::Verdict::FreshRerun, _) => "superseded",
        (staleness::Verdict::StaleLabeled { .. }, _) => "stale",
    };
    out.insert("staleness_verdict".into(), json!(staleness_verdict));
    if let staleness::Verdict::StaleLabeled { label } = &verdict {
        out.insert("stale_label".into(), json!(label));
    }
    if let Some(write_seq) = superseding {
        out.insert("superseding_write_seq".into(), json!(write_seq));
    }

    let rerun = match (&verdict, original_call(events, event)) {
        _ if mode == Mode::Release => None,
        (staleness::Verdict::FreshRerun, Some(call)) => Some(call),
        _ => None,
    };
    let expired_label = match (&verdict, &target) {
        _ if mode == Mode::Release => None,
        (staleness::Verdict::FreshRerun, Some(target)) => ledger
            .superseding(target, seq, staleness::match_mode(tool))
            .map(|write| {
                let kind = match staleness::match_mode(tool) {
                    staleness::MatchMode::ExactPath => "file",
                    staleness::MatchMode::DirectoryContainment => "directory",
                };
                staleness::expired_grant_label(kind, target, write)
            }),
        _ => None,
    };

    Ok(Retrieved {
        result: out,
        verdict,
        superseding_write_seq: superseding,
        rerun,
        expired_label,
        release: (mode == Mode::Release).then_some(seq),
    })
}

fn what_it_holds_now(dir: &std::path::Path, target: &str) -> std::io::Result<String> {
    let full = dir.join(target);
    let file = match full.starts_with(dir) {
        true => crate::tools::beneath::open_read_beneath(dir, &full)?,
        false => crate::storage::atomic::open_regular_file(&full, true)?,
    };
    if file.metadata()?.len() > crate::tools::exec::MAX_TOOL_FILE_BYTES {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("it is larger than the {} MiB Read reads", crate::tools::exec::MAX_TOOL_FILE_BYTES / 1024 / 1024)));
    }
    crate::events::log::sha256_hex_of(std::io::Read::take(file, crate::tools::exec::MAX_TOOL_FILE_BYTES))
}

fn what_the_read_hashed(event: &Event, body: Option<&str>) -> Option<String> {
    let inline = event.payload.get("result").and_then(|result| result.get("file_sha256")).and_then(Value::as_str);
    if let Some(hash) = inline {
        return Some(hash.to_string());
    }
    let filed: Value = serde_json::from_str(body?).ok()?;
    filed.get("file_sha256").and_then(Value::as_str).map(str::to_string)
}

fn restore_spilled(rendered: &mut Value, event: &Event, body: &str) {
    let Some(field) = spillable_field(&event.event_type) else {
        return;
    };
    let Some(payload) = rendered.get_mut("payload").and_then(Value::as_object_mut) else {
        return;
    };
    let restored = match serde_json::from_str::<Value>(body) {
        Ok(parsed) if parsed.is_object() || parsed.is_array() => parsed,
        _ => Value::String(body.to_string()),
    };
    payload.insert(field.to_string(), restored);
    payload.insert("storage".into(), json!("inline"));
}

fn elide_body(rendered: &mut Value, event: &Event, seq: u64, bytes: usize) {
    let Some(field) = spillable_field(&event.event_type) else {
        return;
    };
    let Some(payload) = rendered.get_mut("payload").and_then(Value::as_object_mut) else {
        return;
    };
    let note = format!(
        "[{} of content, still filed at seq {seq}. Retrieve it with `mode` \
         omitted to load all of it.]",
        crate::context::stubs::human_bytes(bytes)
    );
    let replacement = match event.payload.get(field) {
        Some(Value::Object(_)) | None => json!({ "elided": note }),
        _ => Value::String(note),
    };
    payload.insert(field.to_string(), replacement);
}

fn spillable_field(event_type: &str) -> Option<&'static str> {
    match event_type {
        "user_msg" | "model_turn" | "stub_retrieved" => Some("content"),
        "tool_result" => Some("result"),
        _ => None,
    }
}

fn inline_body(event: &Event) -> Option<String> {
    let field = spillable_field(&event.event_type)?;
    match event.payload.get(field)? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::String(_) | Value::Null => None,
        other => Some(other.to_string()),
    }
}

fn apply_mode(
    out: &mut Map<String, Value>,
    mode: Mode,
    args: &Map<String, Value>,
    document: &str,
    events: &[Event],
    seq: u64,
    bounds: &Bounds,
) -> Result<(), String> {
    let lines: Vec<&str> = document.lines().collect();
    out.insert("total_lines".into(), json!(lines.len()));
    out.insert("total_bytes".into(), json!(document.len()));

    match mode {
        Mode::Full | Mode::Release => {}
        Mode::Outline => {
            let card = crate::context::card::compute(document);
            out.insert("shape".into(), json!(card.shape.as_str()));
            out.insert("outline".into(), json!(card.render()));
        }
        Mode::Search => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .filter(|q| !q.is_empty())
                .ok_or(
                    "Retrieve: `mode = \"search\"` needs a `query`. To read \
                     through the document instead, use `mode = \"span\"` with \
                     `from_line`.",
                )?;
            let needle = query.to_lowercase();
            let hits: Vec<(usize, &str)> = lines
                .iter()
                .enumerate()
                .filter(|(_, line)| line.to_lowercase().contains(&needle))
                .map(|(index, line)| (index + 1, *line))
                .collect();
            let shown: Vec<Value> = hits
                .iter()
                .take(bounds.max_matches)
                .map(|(line, text)| json!({"line": line, "text": clip(text)}))
                .collect();
            out.insert("match_count".into(), json!(hits.len()));
            out.insert("matches".into(), Value::Array(shown));
            if hits.len() > bounds.max_matches {
                out.insert(
                    "matches_omitted".into(),
                    json!(hits.len() - bounds.max_matches),
                );
            }
        }
        Mode::Span => {
            let from = args
                .get("from_line")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .max(1) as usize;
            let want = args
                .get("lines")
                .and_then(Value::as_u64)
                .filter(|n| *n > 0)
                .unwrap_or(bounds.span_lines as u64) as usize;
            if from > lines.len() {
                return Err(format!(
                    "Retrieve: `from_line` {from} is past the end. This content \
                     has {} lines; ask for a line inside it.",
                    lines.len()
                ));
            }
            let end = (from - 1).saturating_add(want).min(lines.len());
            out.insert("from_line".into(), json!(from));
            out.insert("to_line".into(), json!(end));
            out.insert("content".into(), json!(lines[from - 1..end].join("\n")));
            if end < lines.len() {
                out.insert("next_line".into(), json!(end + 1));
            }
        }
    }

    if let Some(advice) = retrieval_advice(events, seq, mode, args, lines.len(), bounds) {
        out.insert("retrieval_advice".into(), json!(advice));
    }
    Ok(())
}

fn retrieval_advice(
    events: &[Event],
    seq: u64,
    mode: Mode,
    args: &Map<String, Value>,
    total_lines: usize,
    bounds: &Bounds,
) -> Option<String> {
    if mode != Mode::Span || total_lines == 0 {
        return None;
    }
    let this_span = args
        .get("lines")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .unwrap_or(bounds.span_lines as u64) as usize;

    let mut covered = this_span;
    let mut trips = 1;
    for event in events {
        if event.event_type != "tool_call"
            || event.payload.get("tool").and_then(Value::as_str) != Some("Retrieve")
        {
            continue;
        }
        let Some(call_args) = event.payload.get("args").and_then(Value::as_object) else {
            continue;
        };
        if call_args.get("seq").and_then(Value::as_u64) != Some(seq)
            || call_args.get("mode").and_then(Value::as_str) != Some("span")
        {
            continue;
        }
        trips += 1;
        covered = covered.saturating_add(call_args
            .get("lines")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
            .unwrap_or(bounds.span_lines as u64) as usize);
    }

    if covered.saturating_mul(2) < total_lines {
        return None;
    }
    Some(format!(
        "You have now asked for {covered} of this document's {total_lines} \
         lines across {trips} calls. Past about half, one `mode = \"full\"` \
         load costs less than more slices - each of these is a whole turn."
    ))
}

fn clip(line: &str) -> String {
    const MAX: usize = 200;
    if line.chars().count() <= MAX {
        return line.to_string();
    }
    let mut out: String = line.chars().take(MAX).collect();
    out.push_str("...");
    out
}

fn original_call(events: &[Event], event: &Event) -> Option<(String, Map<String, Value>)> {
    let tool = tool_name(event)?.to_string();
    let args = staleness::call_args(events, event)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    Some((tool, args))
}

fn tool_name(event: &Event) -> Option<&str> {
    event.payload.get("tool").and_then(Value::as_str)
}

fn retrieved_target(events: &[Event], event: &Event) -> Option<String> {
    staleness::call_path(events, event).or_else(|| {
        let tool = tool_name(event)?;
        if tool == "memory" {
            let action = staleness::call_args(events, event)?.get("action")?.as_str()?;
            return matches!(action, "list" | "search" | "read").then(|| staleness::MEMORY_STORE.to_string());
        }
        (staleness::match_mode(tool) == staleness::MatchMode::DirectoryContainment
            && staleness::call_args(events, event).is_some())
        .then(|| ".".to_string())
    })
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_operators_retrieval_bounds_are_what_the_tool_uses() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-retrbounds-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".resolute")).unwrap();
        std::fs::write(
            dir.join(".resolute/config.toml"),
            "[limits]\nretrieve_span_lines = 7\nretrieve_max_matches = 3\n",
        )
        .unwrap();

        let bounds = Bounds::in_dir(&dir);
        assert_eq!(bounds.span_lines, 7);
        assert_eq!(bounds.max_matches, 3);

        let plain = dir.with_extension("elsewhere");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(Bounds::in_dir(&plain), Bounds { on_disk: Some(plain.clone()), ..Bounds::default() });
        assert_eq!(Bounds::default().span_lines, DEFAULT_SPAN_LINES);
        assert_eq!(Bounds::default().max_matches, MAX_MATCHES);

        let body = (0..10)
            .map(|n| format!("needle line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let events = vec![spilled_result(6, body.len())];
        let out = run(
            &events,
            &args(json!({"seq": 6, "mode": "search", "query": "needle"})),
            &|_| Ok(Some(body.clone())),
            bounds,
        )
        .unwrap();
        assert_eq!(
            out.result["match_count"].as_u64(),
            Some(10),
            "the search did not find all ten: {:?}",
            out.result
        );
        assert_eq!(
            out.result["matches"].as_array().map(Vec::len),
            Some(3),
            "the search returned more than the operator's number: {:?}",
            out.result
        );
        assert_eq!(
            out.result["matches_omitted"].as_u64(),
            Some(7),
            "the remainder is not reported against the operator's number: {:?}",
            out.result
        );

        let _ = std::fs::remove_dir_all(&plain);
        let _ = std::fs::remove_dir_all(&dir);
    }
    use super::*;
    use crate::events::Context;

    fn event(seq: u64, kind: &str, payload: Value) -> Event {
        Event {
            seq,
            ts: crate::events::clock::iso8601(0),
            ts_ms: None,
            session: "s_test".into(),
            event_type: kind.into(),
            context: Context::default(),
            payload: payload.as_object().unwrap().clone(),
        }
    }

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn run_inline(events: &[Event], args: &Map<String, Value>) -> Result<Retrieved, String> {
        run(events, args, &|_| Ok(None), Bounds::default())
    }

    fn args_of(v: Value) -> Map<String, Value> {
        args(v)
    }

    fn read_of(seq: u64, path: &str) -> Event {
        event(
            seq,
            "tool_call",
            json!({"tool": "Read", "args": {"path": path}}),
        )
    }

    fn write_of(seq: u64, path: &str) -> Event {
        event(
            seq,
            "tool_call",
            json!({"tool": "Write", "args": {"path": path}}),
        )
    }

    #[test]
    fn a_read_target_swapped_for_a_link_is_not_hashed_through_it() {
        let dir = crate::storage::scratch::root().join(format!("retrieve-link-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("elsewhere.md"), "the same bytes").unwrap();
        std::fs::write(dir.join("notes.md"), "the same bytes").unwrap();
        let hash = crate::events::log::sha256_hex(b"the same bytes");
        let events = vec![event(4, "tool_call", json!({"tool": "Read", "args": {"path": "notes.md"}, "result": {"file_sha256": hash}}))];
        let bounds = || Bounds { on_disk: Some(dir.clone()), ..Bounds::default() };
        let plain = run(&events, &args_of(json!({"seq": 4})), &|_| Ok(None), bounds()).unwrap().result;
        std::fs::remove_file(dir.join("notes.md")).unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere.md"), dir.join("notes.md")).unwrap();
        let linked = run(&events, &args_of(json!({"seq": 4})), &|_| Ok(None), bounds()).unwrap().result;
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(plain["staleness_verdict"], "fresh", "the control failed: an unchanged plain file was not fresh: {plain:?}");
        assert_ne!(linked["staleness_verdict"], "fresh", "Retrieve hashed a Read target through a link that now stands in its place and called the read fresh: {linked:?}");
    }

    #[test]
    fn an_untouched_read_comes_back_fresh() {
        let events = vec![read_of(4, "src/main.rs"), read_of(9, "src/other.rs")];
        let out = run_inline(&events, &args_of(json!({"seq": 4})))
            .unwrap()
            .result;
        assert_eq!(out["staleness_verdict"], "fresh");
        assert_eq!(out["event"]["seq"], 4);
        assert!(out.get("superseding_write_seq").is_none());
    }

    #[test]
    fn a_later_write_to_the_same_path_makes_it_stale() {
        let events = vec![read_of(4, "src/main.rs"), write_of(11, "src/main.rs")];
        let out = run_inline(&events, &args_of(json!({"seq": 4})))
            .unwrap()
            .result;
        assert_ne!(out["staleness_verdict"], "fresh");
        assert_eq!(out["superseding_write_seq"], 11);
    }

    #[test]
    fn a_write_before_the_read_does_not_make_it_stale() {
        let events = vec![write_of(2, "src/main.rs"), read_of(4, "src/main.rs")];
        let out = run_inline(&events, &args_of(json!({"seq": 4})))
            .unwrap()
            .result;
        assert_eq!(out["staleness_verdict"], "fresh");
    }

    #[test]
    fn a_write_to_a_different_path_is_irrelevant() {
        let events = vec![read_of(4, "a.rs"), write_of(11, "b.rs")];
        let out = run_inline(&events, &args_of(json!({"seq": 4})))
            .unwrap()
            .result;
        assert_eq!(out["staleness_verdict"], "fresh");
    }

    #[test]
    fn a_tool_with_no_write_target_is_current_not_an_invented_fourth_verdict() {
        let events = vec![event(
            3,
            "tool_call",
            json!({"tool": "WebSearch", "args": {"query": "rust"}}),
        )];
        let out = run_inline(&events, &args_of(json!({"seq": 3}))).unwrap();
        assert_eq!(out.result["staleness_verdict"], "fresh");
        assert_eq!(out.verdict.as_str(), "current");
    }

    #[test]
    fn a_superseded_read_is_fresh_rerun_and_hands_back_the_call_to_re_run() {
        let events = vec![read_of(4, "src/main.rs"), write_of(11, "src/main.rs")];
        let out = run_inline(&events, &args_of(json!({"seq": 4}))).unwrap();
        assert_eq!(out.verdict.as_str(), "fresh_rerun");
        assert_eq!(out.superseding_write_seq, Some(11));
        let (tool, call_args) = out.rerun.expect("a re-runnable tool must offer the re-run");
        assert_eq!(tool, "Read");
        assert_eq!(call_args["path"], "src/main.rs");
    }

    #[test]
    fn a_read_allowed_once_is_not_re_run_on_that_permission() {
        let events = vec![
            event(4, "tool_call", json!({"tool": "Read", "call_id": "r1", "args": {"path": "/etc/app.conf"}})),
            event(5, "perm_grant", json!({"call_id": "r1", "decision": "granted", "tool": "Read"})),
            write_of(11, "/etc/app.conf"),
        ];
        let out = run_inline(&events, &args_of(json!({"seq": 4}))).unwrap();
        assert_eq!(out.verdict.as_str(), "stale_labeled", "a once grant was spent twice");
        assert!(out.rerun.is_none());
        assert!(out.result["stale_label"].as_str().unwrap().starts_with("[STALE: grant expired"));
    }

    #[test]
    fn a_search_with_no_path_searched_the_project_and_a_write_anywhere_supersedes_it() {
        let events = vec![
            event(4, "tool_call", json!({"tool": "Grep", "args": {"pattern": "fn main"}})),
            write_of(11, "src/deep/inner.rs"),
        ];
        let out = run_inline(&events, &args_of(json!({"seq": 4}))).unwrap();
        assert_eq!(out.superseding_write_seq, Some(11));
        assert_ne!(out.verdict.as_str(), "current");
    }

    #[test]
    fn a_superseded_non_re_runnable_tool_is_stale_labeled() {
        let events = vec![
            event(
                4,
                "tool_call",
                json!({"tool": "Notebook", "args": {"path": "nb.ipynb"}}),
            ),
            write_of(11, "nb.ipynb"),
        ];
        let out = run_inline(&events, &args_of(json!({"seq": 4}))).unwrap();
        assert_eq!(out.verdict.as_str(), "stale_labeled");
        assert!(
            out.rerun.is_none(),
            "a non-re-runnable tool must not re-run"
        );
        let label = out.result["stale_label"].as_str().unwrap();
        assert!(label.starts_with("[STALE:"), "{label}");
        assert!(label.contains("seq 11"), "{label}");
    }

    #[test]
    fn a_missing_seq_says_what_the_range_is() {
        let events = vec![read_of(0, "a"), read_of(7, "b")];
        let err = run_inline(&events, &args_of(json!({"seq": 99}))).unwrap_err();
        assert!(err.contains("0 to 7"), "{err}");
    }

    #[test]
    fn an_empty_log_is_a_clear_error() {
        let err = run_inline(&[], &args(json!({"seq": 1}))).unwrap_err();
        assert!(err.contains("log is empty"), "{err}");
    }

    fn spilled_result(seq: u64, bytes: usize) -> Event {
        event(
            seq,
            "tool_result",
            json!({
                "call_id": "c1",
                "tool": "Read",
                "success": true,
                "result": {"spilled_bytes": bytes},
                "storage": "spilled",
                "blob_hash": "deadbeef",
            }),
        )
    }

    fn document() -> String {
        (1..=500)
            .map(|n| {
                if n % 100 == 0 {
                    format!("## Heading {n}\n")
                } else {
                    format!("line {n} of the document\n")
                }
            })
            .collect()
    }

    #[test]
    fn a_spilled_payload_comes_back_as_the_document_not_as_a_placeholder() {
        let body = document();
        let events = vec![spilled_result(6, body.len())];
        let out = run(
            &events,
            &args(json!({"seq": 6})),
            &|_| Ok(Some(body.clone())),
            Bounds::default(),
        )
        .unwrap();

        let payload = &out.result["event"]["payload"];
        assert!(
            payload["result"]
                .as_str()
                .unwrap_or_default()
                .contains("line 42"),
            "the placeholder came back instead of the document: {payload}"
        );
        assert_eq!(
            payload["storage"], "inline",
            "the agent is holding the content and the event still says it is elsewhere"
        );
    }

    #[test]
    fn the_control_an_inline_payload_is_unchanged() {
        let events = vec![event(
            6,
            "tool_result",
            json!({"call_id": "c1", "tool": "Read", "success": true,
                   "result": {"content": "small"}, "storage": "inline"}),
        )];
        let out = run_inline(&events, &args(json!({"seq": 6}))).unwrap();
        assert_eq!(out.result["event"]["payload"]["result"]["content"], "small");
        assert_eq!(out.result["event"]["payload"]["storage"], "inline");
    }

    #[test]
    fn outline_hands_back_the_same_computed_card_the_window_got() {
        let body = document();
        let events = vec![spilled_result(6, body.len())];
        let out = run(
            &events,
            &args(json!({"seq": 6, "mode": "outline"})),
            &|_| Ok(Some(body.clone())),
            Bounds::default(),
        )
        .unwrap();
        assert_eq!(out.result["mode"], "outline");
        assert_eq!(out.result["shape"], "prose");
        let outline = out.result["outline"].as_str().unwrap();
        assert!(outline.contains("Heading 100"), "{outline}");
        assert_eq!(out.result["total_lines"].as_u64(), Some(500));
    }

    #[test]
    fn search_returns_line_numbers_and_says_how_many_it_dropped() {
        let body = document();
        let events = vec![spilled_result(6, body.len())];
        let out = run(
            &events,
            &args(json!({"seq": 6, "mode": "search", "query": "HEADING"})),
            &|_| Ok(Some(body.clone())),
            Bounds::default(),
        )
        .unwrap();
        assert_eq!(out.result["match_count"].as_u64(), Some(5));
        let first = &out.result["matches"][0];
        assert_eq!(first["line"].as_u64(), Some(100));
        assert!(first["text"].as_str().unwrap().contains("Heading 100"));
    }

    #[test]
    fn search_without_a_query_says_what_to_do_instead() {
        let body = document();
        let events = vec![spilled_result(6, body.len())];
        let err = run(
            &events,
            &args(json!({"seq": 6, "mode": "search"})),
            &|_| Ok(Some(body.clone())),
            Bounds::default(),
        )
        .unwrap_err();
        assert!(err.contains("needs a `query`"), "{err}");
        assert!(err.contains("span"), "the error names no next step: {err}");
    }

    #[test]
    fn a_span_answers_with_the_line_it_stopped_at_so_the_next_call_carries_on() {
        let body = document();
        let events = vec![spilled_result(6, body.len())];
        let call = |from: u64| {
            run(
                &events,
                &args(json!({"seq": 6, "mode": "span", "from_line": from, "lines": 10})),
                &|_| Ok(Some(body.clone())),
                Bounds::default(),
            )
            .unwrap()
        };

        let first = call(1);
        assert_eq!(first.result["from_line"].as_u64(), Some(1));
        assert_eq!(first.result["to_line"].as_u64(), Some(10));
        assert_eq!(first.result["next_line"].as_u64(), Some(11));
        assert!(
            first.result["content"]
                .as_str()
                .unwrap()
                .contains("line 10")
        );
        assert!(
            !first.result["content"]
                .as_str()
                .unwrap()
                .contains("line 11")
        );

        let second = call(first.result["next_line"].as_u64().unwrap());
        assert!(
            second.result["content"]
                .as_str()
                .unwrap()
                .starts_with("line 11")
        );
    }

    #[test]
    fn the_cursor_is_absent_at_the_end_rather_than_pointing_past_it() {
        let body = document();
        let events = vec![spilled_result(6, body.len())];
        let out = run(
            &events,
            &args(json!({"seq": 6, "mode": "span", "from_line": 495, "lines": 50})),
            &|_| Ok(Some(body.clone())),
            Bounds::default(),
        )
        .unwrap();
        assert_eq!(out.result["to_line"].as_u64(), Some(500));
        assert!(
            out.result.get("next_line").is_none(),
            "the cursor points past the end of the document"
        );
    }

    #[test]
    fn a_span_longer_than_a_count_can_hold_reads_to_the_end() {
        let body = document();
        let mut events = vec![spilled_result(6, body.len())];
        events.push(event(
            10,
            "tool_call",
            json!({"tool": "Retrieve", "args": {"seq": 6, "mode": "span", "lines": u64::MAX}}),
        ));
        let out = run(
            &events,
            &args(json!({"seq": 6, "mode": "span", "from_line": 495, "lines": u64::MAX})),
            &|_| Ok(Some(body.clone())),
            Bounds::default(),
        )
        .expect("a span the model asked to run to the end was not answered");
        assert_eq!(out.result["from_line"].as_u64(), Some(495));
        assert_eq!(out.result["to_line"].as_u64(), Some(500), "{:?}", out.result);
        assert!(out.result.get("next_line").is_none(), "{:?}", out.result);
    }

    #[test]
    fn a_span_past_the_end_says_how_long_the_document_is() {
        let body = document();
        let events = vec![spilled_result(6, body.len())];
        let err = run(
            &events,
            &args(json!({"seq": 6, "mode": "span", "from_line": 9000})),
            &|_| Ok(Some(body.clone())),
            Bounds::default(),
        )
        .unwrap_err();
        assert!(err.contains("500 lines"), "{err}");
    }

    #[test]
    fn past_half_the_document_the_tool_says_one_load_would_be_cheaper() {
        let body = document();
        let mut events = vec![spilled_result(6, body.len())];
        for seq in 10..13 {
            events.push(event(
                seq,
                "tool_call",
                json!({"tool": "Retrieve",
                       "args": {"seq": 6, "mode": "span", "lines": 100}}),
            ));
        }
        let out = run(
            &events,
            &args(json!({"seq": 6, "mode": "span", "from_line": 301, "lines": 100})),
            &|_| Ok(Some(body.clone())),
            Bounds::default(),
        )
        .unwrap();
        let advice = out.result["retrieval_advice"].as_str().unwrap();
        assert!(
            advice.contains("400 of this document's 500 lines"),
            "{advice}"
        );
        assert!(advice.contains("4 calls"), "{advice}");
    }

    #[test]
    fn the_control_a_first_small_span_is_given_no_advice() {
        let body = document();
        let events = vec![spilled_result(6, body.len())];
        let out = run(
            &events,
            &args(json!({"seq": 6, "mode": "span", "from_line": 1, "lines": 20})),
            &|_| Ok(Some(body.clone())),
            Bounds::default(),
        )
        .unwrap();
        assert!(out.result.get("retrieval_advice").is_none());
    }

    #[test]
    fn the_staleness_guard_still_runs_on_every_verb() {
        let body = document();
        let mut events = vec![
            event(
                5,
                "tool_call",
                json!({"call_id": "c1", "tool": "Read", "args": {"path": "src/main.rs"}}),
            ),
            event(
                6,
                "tool_result",
                json!({"call_id": "c1", "tool": "Read",
                       "success": true, "result": {"spilled_bytes": body.len()},
                       "storage": "spilled", "blob_hash": "deadbeef"}),
            ),
        ];
        events.push(write_of(11, "src/main.rs"));

        for mode in ["outline", "search", "span"] {
            let mut call = json!({"seq": 6, "mode": mode});
            call["query"] = json!("line");
            let out = run(
                &events,
                &args(call),
                &|_| Ok(Some(body.clone())),
                Bounds::default(),
            )
            .unwrap();
            assert_ne!(
                out.result["staleness_verdict"], "fresh",
                "`{mode}` reported fresh content that a later write superseded"
            );
            assert_eq!(out.superseding_write_seq, Some(11), "mode {mode}");
        }
    }

    #[test]
    fn an_unknown_mode_names_the_ones_that_exist() {
        let events = vec![read_of(4, "src/main.rs")];
        let err = run_inline(&events, &args(json!({"seq": 4, "mode": "grep"}))).unwrap_err();
        assert!(err.contains("outline"), "{err}");
        assert!(err.contains("span"), "{err}");
    }

    #[test]
    fn a_verb_on_an_event_with_no_body_says_so_rather_than_returning_nothing() {
        let events = vec![event(
            4,
            "session_start",
            json!({"project_path": "/p", "model_id": "m", "config_snapshot": {}}),
        )];
        let err = run_inline(&events, &args(json!({"seq": 4, "mode": "outline"}))).unwrap_err();
        assert!(err.contains("session_start"), "{err}");
        assert!(
            err.contains("`mode` omitted"),
            "the error names no way out: {err}"
        );
    }

    #[test]
    fn release_asks_the_pruner_rather_than_answering_itself() {
        let events = vec![spilled_result(4, 40_000)];
        let out = run_inline(&events, &args(json!({"seq": 4, "mode": "release"}))).unwrap();
        assert_eq!(out.release, Some(4));
        assert_eq!(out.result["mode"], json!("release"));
        assert!(
            !out.result.contains_key("released"),
            "nothing may claim a release the pruner has not agreed to: {:?}",
            out.result
        );
    }

    #[test]
    fn release_hands_no_document_back() {
        let events = vec![spilled_result(4, 40_000)];
        let out = run(
            &events,
            &args(json!({"seq": 4, "mode": "release"})),
            &|_| Ok(Some(document())),
            Bounds::default(),
        )
        .unwrap();
        let rendered = out.result["event"].to_string();
        assert!(
            !rendered.contains("Heading 1"),
            "the document came back with the release: {rendered}"
        );
        assert!(rendered.contains("still filed at seq 4"), "{rendered}");
        let full = run(
            &events,
            &args(json!({"seq": 4})),
            &|_| Ok(Some(document())),
            Bounds::default(),
        )
        .unwrap();
        assert!(full.result["event"].to_string().contains("Heading 1"));
    }

    #[test]
    fn release_survives_a_document_that_is_already_gone() {
        let events = vec![spilled_result(4, 40_000)];
        let gone = |_: &Event| Err("the blob is not on disk".to_string());
        let out = run(
            &events,
            &args(json!({"seq": 4, "mode": "release"})),
            &gone,
            Bounds::default(),
        )
        .expect("a release must not need the body");
        assert_eq!(out.release, Some(4));
        let err = run(
            &events,
            &args(json!({"seq": 4, "mode": "outline"})),
            &gone,
            Bounds::default(),
        )
        .unwrap_err();
        assert!(err.contains("no longer stored"), "{err}");
    }

    #[test]
    fn a_release_never_proposes_a_re_run() {
        let events = vec![read_of(4, "src/main.rs"), write_of(11, "src/main.rs")];
        let read_back = run_inline(&events, &args(json!({"seq": 4}))).unwrap();
        assert!(read_back.rerun.is_some(), "the fixture is not superseded");

        let out = run_inline(&events, &args(json!({"seq": 4, "mode": "release"}))).unwrap();
        assert!(out.rerun.is_none(), "a release re-ran the tool");
        assert!(out.expired_label.is_none());
        assert_eq!(
            out.result["staleness_verdict"],
            json!("superseded"),
            "the verdict is still worth telling the agent"
        );
    }

    #[test]
    fn the_unknown_mode_message_names_release_too() {
        let events = vec![spilled_result(4, 40_000)];
        let err = run_inline(&events, &args(json!({"seq": 4, "mode": "drop"}))).unwrap_err();
        assert!(err.contains("release"), "{err}");
    }

    #[test]
    fn released_result_fills_in_what_the_pruner_measured() {
        let mut out = Map::new();
        released_result(&mut out, 40_000, 10_000);
        assert_eq!(out["released"], json!(true));
        assert_eq!(out["total_bytes"], json!(40_000));
        assert_eq!(out["tokens_freed"], json!(10_000));
    }
}

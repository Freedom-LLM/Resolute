#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use std::path::{Path, PathBuf};

fn src_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn shipping(text: &str) -> String {
    source::strip_test_blocks(text)
}

#[derive(Debug)]
struct Site {
    event_type: String,
    keys: Vec<String>,
    at: String,
}

fn keys_in(block: &str, receiver: &str) -> Option<Vec<String>> {
    let calls = regex::Regex::new(r"\.\s*insert\s*\(").unwrap();
    let mut keys = Vec::new();
    for call in calls.find_iter(block) {
        let before = block[..call.start()].trim_end();
        let start = before.char_indices().rev()
            .take_while(|(_, c)| c.is_alphanumeric() || *c == '_' || (!c.is_ascii() && !c.is_whitespace()))
            .map(|(at, _)| at).last().unwrap_or(before.len());
        if &before[start..] != receiver { continue; }
        if before[..start].trim_end().ends_with(['.', ':']) { continue; }
        let key = block[call.end()..].trim_start();
        let rest = key.strip_prefix('"')?;
        let name = rest.split('"').next()?;
        if name.contains('\\') { return None; }
        keys.push(name.to_string());
    }
    Some(keys)
}

const LOOKBACK: usize = 40;

fn string_constants(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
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
        if !tail.trim_start().starts_with("&str") {
            continue;
        }
        let Some(value) = tail
            .split_once('=')
            .and_then(|(_, v)| v.trim().strip_prefix('"').and_then(|v| v.split('"').next()))
        else {
            continue;
        };
        out.push((name.trim().to_string(), value.to_string()));
    }
    out
}

fn event_type_of(argument: &str, constants: &[(String, String)]) -> Option<String> {
    let argument = argument.trim();
    if let Some(literal) = argument
        .strip_prefix('"')
        .and_then(|rest| rest.split('"').next())
    {
        return resolute::events::lookup(literal).map(|_| literal.to_string());
    }
    let first = argument.split(',').next()?.trim();
    let last = first
        .trim_end_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .rsplit("::")
        .next()?;
    if last.is_empty() {
        return None;
    }
    constants
        .iter()
        .filter(|(name, _)| name == last)
        .find_map(|(_, value)| resolute::events::lookup(value).map(|_| value.to_string()))
}

fn sites(text: &str, file: &str, constants: &[(String, String)]) -> (Vec<Site>, Vec<String>) {
    let held = shipping(text);
    let lines: Vec<&str> = held.lines().collect();
    let mut found = Vec::new();
    let mut unreadable = Vec::new();

    for (n, line) in lines.iter().enumerate() {
        let Some(before) = line.find(".record") else {
            continue;
        };
        let after = &line[before + ".record".len()..];
        let call = after.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
        let Some(args) = call.strip_prefix('(') else {
            continue;
        };
        let Some(event_type) = event_type_of(args, constants) else {
            let forwarder = args.trim_start().starts_with("event_type");
            if args.contains("payload") && !forwarder {
                unreadable.push(format!("{file}:{}", n + 1));
            }
            continue;
        };

        let Some(second) = args.split(',').nth(1).map(str::trim) else {
            continue;
        };
        let passed = second.split(')').next().unwrap_or(second).trim();
        let simple = !passed.is_empty()
            && passed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !simple {
            unreadable.push(format!("{file}:{}", n + 1));
            continue;
        }
        let built = format!("let mut {passed} = ");
        let rebound = format!("let {passed} = ");
        let from = n.saturating_sub(LOOKBACK);
        let mut anchor = None;
        for (offset, earlier) in lines[from..n].iter().enumerate().rev() {
            if earlier.contains(&built)
                && (earlier.contains("Map::new()") || earlier.contains("Map::default()"))
            {
                anchor = Some(from + offset);
                break;
            }
            if earlier.contains(&rebound) || earlier.contains(&built) {
                break;
            }
        }
        let keys = anchor.and_then(|start| keys_in(&lines[start..n].join("\n"), passed));
        match keys {
            Some(keys) => found.push(Site {
                event_type,
                keys,
                at: format!("{file}:{}", n + 1),
            }),
            None => unreadable.push(format!("{file}:{}", n + 1)),
        }
    }
    (found, unreadable)
}

fn scan() -> (Vec<Site>, Vec<String>) {
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    files.sort();
    let whole: String = files
        .iter()
        .map(|p| reads::must_read(p))
        .collect::<Vec<_>>()
        .join("\n");
    let constants = string_constants(&whole);
    let mut all = Vec::new();
    let mut unreadable = Vec::new();
    for path in &files {
        let text = reads::must_read(path);
        let name = path
            .strip_prefix(src_root())
            .unwrap_or(path)
            .display()
            .to_string();
        let (found, blind) = sites(&text, &name, &constants);
        all.extend(found);
        unreadable.extend(blind);
    }
    (all, unreadable)
}

#[test]
fn every_readable_writer_supplies_the_required_fields_of_the_event_it_names() {
    let (sites, _) = scan();
    assert!(
        sites.len() > 40,
        "the scan read {} writers, which means it is not reading the tree",
        sites.len()
    );

    let mut broken: Vec<String> = Vec::new();
    for site in &sites {
        let Some(schema) = resolute::events::lookup(&site.event_type) else {
            continue;
        };
        for field in schema.fields.iter().filter(|f| f.required) {
            if !site.keys.iter().any(|key| key == field.name) {
                broken.push(format!(
                    "{}: writes `{}` without required field `{}` — the validator \
                     refuses it and the event never lands (keys: {:?})",
                    site.at, site.event_type, field.name, site.keys
                ));
            }
        }
    }
    assert!(
        broken.is_empty(),
        "these writers build a payload the validator rejects, so the event is \
         dropped in silence:\n  {}",
        broken.join("\n  ")
    );
}

#[test]
fn the_writers_this_gate_cannot_read_do_not_grow() {
    const CEILING: usize = 33;
    let (_, unreadable) = scan();
    println!("Unreadable record writers: {}", unreadable.len());
    assert!(
        unreadable.len() <= CEILING,
        "{} `record` sites build their payload in a way this gate cannot read, \
         above the reviewed ceiling of {CEILING}. A payload the scanner cannot \
         see is one the validator can reject in silence:\n  {}",
        unreadable.len(),
        unreadable.join("\n  ")
    );
}

#[test]
fn control_the_scanner_catches_a_missing_required_field_and_accepts_a_complete_one() {
    let schema =
        resolute::events::lookup("retry_exhausted").expect("the event catalog declares it");
    assert!(
        schema.fields.iter().filter(|f| f.required).count() == 1,
        "this control is written around a one-required-field event and the \
         schema has changed: {:?}",
        schema.fields
    );

    let complete = r#"
        fn writer() {
            let mut payload = serde_json::Map::new();
            payload.insert("path".into(), serde_json::Value::from(path.clone()));
            let _ = session.record("retry_exhausted", payload);
        }
    "#;
    let (found, blind) = sites(complete, "control.rs", &[]);
    assert!(blind.is_empty(), "the complete writer read as unreadable");
    assert_eq!(found.len(), 1, "the scanner did not find the writer");
    assert_eq!(found[0].keys, vec!["path".to_string()]);

    let missing = r#"
        fn writer() {
            let mut payload = serde_json::Map::new();
            payload.insert("reason".into(), serde_json::Value::from(why));
            let _ = session.record("retry_exhausted", payload);
        }
    "#;
    let (found, _) = sites(missing, "control.rs", &[]);
    assert_eq!(found.len(), 1);
    assert!(
        !found[0].keys.iter().any(|k| k == "path"),
        "the scanner reported a key the source does not insert, so a missing \
         field would read as present"
    );

    let neighbor = r#"
        fn writer() {
            let mut earlier = serde_json::Map::new();
            earlier.insert("path".into(), serde_json::Value::from(p));
            let _ = session.record("other_event", earlier);
            let mut payload = serde_json::Map::new();
            payload.insert("reason".into(), serde_json::Value::from(why));
            let _ = session.record("retry_exhausted", payload);
        }
    "#;
    let (found, _) = sites(neighbor, "control.rs", &[]);
    let last = found.last().expect("the second writer was not found");
    assert_eq!(last.event_type, "retry_exhausted");
    assert!(
        !last.keys.iter().any(|k| k == "path"),
        "a key from the previous payload was credited to this one, so the block \
         bound is not bounding: {:?}",
        last.keys
    );
}

#[test]
fn control_a_rebound_payload_is_unreadable_rather_than_credited_to_the_wrong_map() {
    let rebound = r#"
        fn writer() {
            let mut payload = serde_json::Map::new();
            payload.insert("path".into(), serde_json::Value::from(p));
            let _ = session.record("retry_exhausted", payload);
            let payload = change.payload();
            let _ = session.record("retry_exhausted", payload);
        }
    "#;
    let (found, blind) = sites(rebound, "control.rs", &[]);
    assert_eq!(
        found.len(),
        1,
        "the rebound payload was credited the keys of the earlier map, so a \
         correct writer reads as broken: {found:?}"
    );
    assert_eq!(found[0].keys, vec!["path".to_string()]);
    assert_eq!(
        blind.len(),
        1,
        "a payload this scanner cannot read must be counted as unreadable, not \
         dropped: {blind:?}"
    );

    let direct = r#"
        fn writer() {
            let mut payload = serde_json::Map::new();
            payload.insert("path".into(), serde_json::Value::from(p));
            let _ = session.record("retry_exhausted", payload);
            let _ = session.record("retry_exhausted", payload);
        }
    "#;
    let (found, blind) = sites(direct, "control.rs", &[]);
    assert_eq!(
        found.len(),
        2,
        "the rule stopped the scanner reading a payload that was NOT rebound, \
         which would blind it rather than narrow it: {found:?} {blind:?}"
    );
    assert!(
        found
            .iter()
            .all(|site| site.keys == vec!["path".to_string()]),
        "{found:?}"
    );
}

#[test]
fn a_written_map_is_read_before_its_error_is_propagated_or_matched() {
    for call in ["session.record(\"user_msg\", payload)?;", "if let Err(err) = session.record(\"user_msg\", payload) {"] {
        let text = format!("let mut payload = Map::new();\npayload.insert(\"content\".into(), value);\n{call}");
        let (found, blind) = sites(&text, "control.rs", &[]);
        assert!(blind.is_empty());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].keys, vec!["content"]);
    }
}

#[test]
fn only_the_recorded_map_supplies_its_fields() {
    let text = r#"
        let mut payload = Map::new();
        payload.insert("reason".into(), value);
        unrelated.insert("path".into(), value);
        self.payload.insert("path".into(), value);
        other_payload.insert("path".into(), value);
        unrelated.insert(dynamic_key, value);
        session.record("retry_exhausted", payload);
    "#;
    let (found, blind) = sites(text, "control.rs", &[]);
    assert!(blind.is_empty());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].keys, vec!["reason"]);
    assert_eq!(keys_in("payload . insert (\"path\".into(), value);", "payload"), Some(vec!["path".into()]));
    assert!(keys_in("payload.insert(dynamic_key, value);", "payload").is_none());
}

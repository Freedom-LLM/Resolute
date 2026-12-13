use crate::config::schema::{self, Field, Ty};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finding {
    Missing {
        key: String,
        default: String,
    },
}

impl Finding {
    pub fn prompt(&self) -> String {
        match self {
            Finding::Missing { key, default } => format!("Config key '{key}' is missing. Add with default value ({default})? [Y/n]"),
        }
    }
}

pub fn inspect(doc: &toml_edit::DocumentMut) -> Vec<Finding> {
    let mut findings = Vec::new();

    let body = doc.to_string();
    let mentioned = mentioned_keys(&body);
    let reference = crate::setup::silent::reference_config();
    let header = reference.lines().next().unwrap_or_default();
    let written_as_the_reference = body.lines().any(|line| line == header);
    let candidates: Vec<String> = if written_as_the_reference {
        keys_with_defaults()
    } else {
        Vec::new()
    };
    for key in candidates {
        if lookup(doc, &key).is_some() || mentioned.contains(&key) {
            continue;
        }
        let Some(default) = default_for(&key) else {
            continue;
        };
        findings.push(Finding::Missing {
            key,
            default,
        });
    }

    findings
}

fn keys_with_defaults() -> Vec<String> {
    fn walk(fields: &[Field], prefix: &str, out: &mut Vec<String>) {
        for field in fields {
            let path = if prefix.is_empty() {
                field.key.to_string()
            } else {
                format!("{prefix}.{}", field.key)
            };
            match &field.ty {
                Ty::Table(inner) => walk(inner, &path, out),
                Ty::MapOf(_) => {}
                _ if field.default.is_some() => out.push(path),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(schema::ROOT, "", &mut out);
    out
}

fn mentioned_keys(body: &str) -> std::collections::HashSet<String> {
    let mut mentioned = std::collections::HashSet::new();
    let mut table = String::new();
    for line in body.lines() {
        let line = line.trim_start_matches('#').trim();
        if let Some(header) = line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            table = header.trim().to_string();
            continue;
        }
        let Some((name, _)) = line.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || name.contains(char::is_whitespace) {
            continue;
        }
        mentioned.insert(if table.is_empty() {
            name.to_string()
        } else {
            format!("{table}.{name}")
        });
    }
    mentioned
}

pub fn add_missing(doc: &mut toml_edit::DocumentMut, key: &str, default: &str) -> bool {
    if lookup(doc, key).is_some() {
        return false;
    }
    let Ok(value) = default.parse::<toml_edit::Value>() else {
        return false;
    };
    let parts: Vec<&str> = key.split('.').collect();
    let (last, prefix) = parts.split_last().expect("a key has at least one segment");
    let only_comments = doc.as_table().is_empty();
    let comments = doc.trailing().as_str().unwrap_or_default().to_string();
    let mut target = doc.as_table_mut();
    for part in prefix {
        let Some(inner) = target
            .entry(part)
            .or_insert(toml_edit::Item::Table(toml_edit::Table::new()))
            .as_table_mut()
        else {
            return false;
        };
        target = inner;
    }
    target.insert(last, toml_edit::Item::Value(value));
    if only_comments && !comments.is_empty() {
        let comments = format!("{}\n\n", comments.trim_end());
        doc.set_trailing("");
        match prefix.first() {
            Some(table) => {
                if let Some(table) = doc.get_mut(table).and_then(toml_edit::Item::as_table_mut) {
                    table.decor_mut().set_prefix(comments);
                }
            }
            None => {
                if let Some(mut key) = doc.as_table_mut().key_mut(last) {
                    key.leaf_decor_mut().set_prefix(comments);
                }
            }
        }
    }
    true
}

fn lookup<'a>(doc: &'a toml_edit::DocumentMut, path: &str) -> Option<&'a toml_edit::Item> {
    let mut parts = path.split('.');
    let mut item = doc.get(parts.next()?)?;
    for part in parts {
        item = item.get(part)?;
    }
    Some(item)
}

fn default_for(path: &str) -> Option<String> {
    let mut fields: &[Field] = schema::ROOT;
    let mut parts = path.split('.').peekable();
    while let Some(part) = parts.next() {
        let field = schema::lookup(fields, part)?;
        if parts.peek().is_none() {
            return field.default.map(schema::DefaultVal::written_as);
        }
        match &field.ty {
            Ty::Table(inner) => fields = inner,
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(body: &str) -> toml_edit::DocumentMut {
        body.parse().unwrap()
    }

    #[test]
    fn a_config_using_only_known_keys_reports_nothing() {
        let findings = inspect(&doc("default_mode = \"deep-reasoning\"\nmax_turns = 20\n"));
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn an_empty_config_reports_nothing() {
        assert!(inspect(&doc("")).is_empty());
    }

    #[test]
    fn an_unknown_key_is_left_for_the_loader() {
        assert!(
            inspect(&doc("nonsense_key = 1\n")).is_empty(),
            "the loader names keys this binary does not read"
        );
    }

    #[test]
    fn known_table_keys_are_not_reported_as_unknown() {
        assert!(inspect(&doc("[daemon]\nsocket_path = \"/tmp/s\"\n")).is_empty());
    }

    #[test]
    fn the_missing_prompt_is_the_declared_sentence() {
        let finding = Finding::Missing {
            key: "daemon_log.compressed_retain_days".into(),
            default: "10".into(),
        };
        assert_eq!(
            finding.prompt(),
            "Config key 'daemon_log.compressed_retain_days' is missing. Add with default value (10)? [Y/n]"
        );
    }

    #[test]
    fn defaults_resolve_through_nested_tables() {
        assert_eq!(default_for("default_mode").as_deref(), Some("\"none\""));
        assert_eq!(default_for("max_turns"), None);
        assert_eq!(default_for("daemon_log.retain_days").as_deref(), Some("5"));
        assert_eq!(default_for("no.such.key"), None);
    }

    #[test]
    fn inspecting_changes_nothing_and_answers_only_what_can_be_acted_on() {
        let d = doc("log_retention = 1\nnonsense = 2\n");
        let before = d.to_string();
        let findings = inspect(&d);
        assert_eq!(d.to_string(), before, "the walk rewrote what it was reading");
        let every_shape = [
            Finding::Missing {
                key: "a_key".into(),
                default: "1".into(),
            },
        ];
        for finding in every_shape.iter().chain(findings.iter()) {
            assert!(
                finding.prompt().ends_with("[Y/n]"),
                "the walk answers with something it asks the operator nothing \
                 about: {}",
                finding.prompt()
            );
        }
    }

    #[test]
    fn a_reference_file_missing_a_key_is_told_which_one() {
        let reference = crate::setup::silent::reference_config();
        assert!(
            inspect(&doc(&reference)).is_empty(),
            "the reference this binary writes already names every key"
        );
        let incomplete: String = reference
            .lines()
            .filter(|line| !line.starts_with("# retain_days ="))
            .map(|line| format!("{line}\n"))
            .collect();
        let findings = inspect(&doc(&incomplete));
        assert_eq!(
            findings,
            vec![Finding::Missing {
                key: "daemon_log.retain_days".into(),
                default: "5".into(),
            }],
            "{incomplete}"
        );
        assert_eq!(
            findings[0].prompt(),
            "Config key 'daemon_log.retain_days' is missing. Add with default value (5)? [Y/n]"
        );
        let set = incomplete.replace("# [daemon_log]", "[daemon_log]\nretain_days = 9");
        assert!(inspect(&doc(&set)).is_empty(), "a key the operator set is not missing");

        let mut answered = doc(&incomplete);
        assert!(add_missing(&mut answered, "daemon_log.retain_days", "5"));
        let written = answered.to_string();
        assert_eq!(
            written.lines().next(),
            reference.lines().next(),
            "the added key went above the file's own header:\n{written}"
        );
        assert!(written.ends_with("[daemon_log]\nretain_days = 5\n"), "{written}");
        assert!(inspect(&doc(&written)).is_empty(), "{written}");
        let mut top = doc(&reference.replace("# default_mode =", "# gone ="));
        assert!(add_missing(&mut top, "default_mode", "\"none\""));
        assert_eq!(top.to_string().lines().next(), reference.lines().next());
        assert_eq!(top["default_mode"].as_str(), Some("none"));
    }

    #[test]
    fn a_yes_writes_the_key_at_its_default_and_keeps_every_other_value() {
        let mut d = doc("[daemon_log]\nmax_size_mb = 25\n");
        assert!(add_missing(&mut d, "daemon_log.retain_days", "5"));
        assert_eq!(d["daemon_log"]["retain_days"].as_integer(), Some(5));
        assert_eq!(d["daemon_log"]["max_size_mb"].as_integer(), Some(25));
        assert!(!add_missing(&mut d, "daemon_log.retain_days", "7"), "a present key is never overwritten");
        assert_eq!(d["daemon_log"]["retain_days"].as_integer(), Some(5));
        let mut top = doc("");
        assert!(add_missing(&mut top, "default_mode", "\"none\""));
        assert_eq!(top["default_mode"].as_str(), Some("none"));
    }
}

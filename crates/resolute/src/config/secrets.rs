use super::diag::Diagnostics;
use super::merge::join;
use super::value::{Node, Origin, Scalar, Table, get};

pub const SECRETS_PREFIX: &str = "secrets:";

pub fn resolve_secret_refs(table: &mut Table, secrets: &Table, diags: &mut Diagnostics) {
    walk_strings(table, "", &mut |origin, path, text| {
        let key = text.strip_prefix(SECRETS_PREFIX)?;

        match get(secrets, key).and_then(|e| e.node.as_str().map(str::to_string)) {
            Some(value) if !value.trim().is_empty() && !value.starts_with(SECRETS_PREFIX) => Some(value),
            Some(_) => {
                diags.fatal(format!("Secret reference 'secrets:{key}' in '{path}' at {} must contain a nonempty value, not another secrets reference. Set it in your secrets file, then run `resolute config check`.", location(origin)));
                None
            }
            None => {
                diags.fatal(format!(
                    "Secret reference 'secrets:{key}' in '{path}' at {} is missing or is not a string. An empty value is refused. Set that exact key in your secrets file or change '{path}', then run `resolute config check`. No request will be sent.",
                    location(origin)
                ));
                None
            }
        }
    });
}

static CREDENTIAL_VARIABLES: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

pub fn credential_variables() -> Vec<String> {
    CREDENTIAL_VARIABLES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .cloned()
        .collect()
}

fn named_as_a_credential(name: &str) {
    if crate::sandbox::policy::RUNTIME_ENVIRONMENT.contains(&name) {
        return;
    }
    CREDENTIAL_VARIABLES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(name.to_string());
}

pub fn resolve_env_refs(table: &mut Table, diags: &mut Diagnostics) {
    walk_strings(table, "", &mut |origin, path, text| {
        let opened = text.strip_prefix("${")?;
        let Some(name) = opened.strip_suffix('}') else {
            diags.fatal(format!("Unterminated environment reference in '{path}' at {}. Use ${{NAME}}, then run `resolute config check`.", location(origin)));
            return None;
        };
        if name.is_empty() || name.contains(['{', '}', '$']) {
            diags.fatal(format!("Invalid environment reference in '{path}' at {}. Use ${{NAME}} with a nonempty variable name, then run `resolute config check`.", location(origin)));
            return None;
        }
        named_as_a_credential(name);

        match std::env::var(name) {
            Ok(value) if !value.trim().is_empty() && !value.starts_with(SECRETS_PREFIX) && !value.starts_with("${") => Some(value),
            _ => {
                diags.fatal(format!(
                    "Environment variable '{name}' referenced by '{path}' at {} is unset, empty, non-Unicode, or another reference. Export a nonempty literal value or change '{path}', then run `resolute config check`. No request will be sent.",
                    location(origin)
                ));
                None
            }
        }
    });
}

fn location(origin: &Origin) -> String {
    match &origin.file {
        Some(path) => format!("{} ({})", path.display(), origin.describe()),
        None => origin.describe(),
    }
}

fn walk_strings<F>(table: &mut Table, path: &str, f: &mut F)
where
    F: FnMut(&Origin, &str, &str) -> Option<String>,
{
    for (key, entry) in table.iter_mut() {
        let child = join(path, key);
        let origin = entry.origin.clone();
        let mut named = None;
        match &mut entry.node {
            Node::Scalar(Scalar::String(text)) => {
                if let Some(replacement) = f(&origin, &child, text) {
                    named = Some(std::mem::replace(text, replacement));
                }
            }
            Node::Table(inner) => walk_strings(inner, &child, f),
            Node::Array(items) => {
                let written = written_value(&Node::Array(items.clone())).to_string();
                let mut replaced = false;
                let mut noting = |origin: &Origin, path: &str, text: &str| {
                    let replacement = f(origin, path, text);
                    replaced |= replacement.is_some();
                    replacement
                };
                for (i, item) in items.iter_mut().enumerate() {
                    walk_item(item, &origin, &format!("{child}[{i}]"), &mut noting);
                }
                if replaced {
                    named = Some(written);
                }
            }
            _ => {}
        }
        if let Some(named) = named {
            entry.reference.get_or_insert(named);
        }
    }
}

fn walk_item(node: &mut Node, origin: &Origin, path: &str, f: &mut dyn FnMut(&Origin, &str, &str) -> Option<String>) {
    match node {
        Node::Scalar(Scalar::String(text)) => {
            if let Some(value) = f(origin, path, text) { *text = value; }
        }
        Node::Table(table) => walk_strings(table, path, &mut &mut *f),
        Node::Array(items) => {
            for (index, item) in items.iter_mut().enumerate() {
                walk_item(item, origin, &format!("{path}[{index}]"), f);
            }
        }
        _ => {}
    }
}

fn written_value(node: &Node) -> toml_edit::Value {
    match node {
        Node::Scalar(Scalar::String(value)) => toml_edit::Value::from(value.clone()),
        Node::Scalar(Scalar::Integer(value)) => toml_edit::Value::from(*value),
        Node::Scalar(Scalar::Float(value)) => toml_edit::Value::from(*value),
        Node::Scalar(Scalar::Boolean(value)) => toml_edit::Value::from(*value),
        Node::Scalar(Scalar::Datetime(value)) => value.parse().expect("a parsed configuration datetime"),
        Node::Array(items) => {
            let mut array = toml_edit::Array::new();
            for item in items { array.push(written_value(item)); }
            toml_edit::Value::Array(array)
        }
        Node::Table(table) => {
            let mut inline = toml_edit::InlineTable::new();
            for (key, entry) in table {
                let value = match entry.reference.as_deref() {
                    Some(named) if matches!(entry.node, Node::Array(_)) => named.parse().expect("a written configuration array"),
                    Some(named) => toml_edit::Value::from(named),
                    None => written_value(&entry.node),
                };
                inline.insert(key, value);
            }
            toml_edit::Value::InlineTable(inline)
        }
    }
}

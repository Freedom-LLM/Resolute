pub mod authority;
pub mod diag;
pub mod edit;
pub mod held;
pub mod load;
pub mod merge;
pub mod schema;
pub mod secrets;
pub mod validate;
pub mod value;

pub(crate) const RETIRED_MAIL_TABLE: &str = "agent_email";

use std::path::Path;

use diag::Diagnostics;
use value::{Entry, Layer, Table};

#[derive(Clone, Debug)]
pub struct Config {
    table: Table,
    diagnostics: Diagnostics,
    pub(crate) secret_values: SecretValues,
}

#[derive(Clone, Default)]
pub(crate) struct SecretValues(pub Vec<(String, String)>);

impl std::fmt::Debug for SecretValues {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} secret values withheld", self.0.len())
    }
}

impl Config {
    pub fn get(&self, path: &str) -> Option<&Entry> {
        value::get(&self.table, path)
    }

    pub fn written_in_a_layer(&self, path: &str) -> Option<&Entry> {
        self.get(path).filter(|entry| entry.origin.layer != value::Layer::Default)
    }

    pub fn table(&self) -> &Table {
        &self.table
    }

    pub fn diagnostics(&self) -> &Diagnostics {
        &self.diagnostics
    }

    pub fn warnings(&self) -> impl Iterator<Item = &diag::Diagnostic> {
        self.diagnostics.warnings()
    }
}

pub(crate) fn built_in() -> &'static Config {
    static BUILT_IN: std::sync::OnceLock<Config> = std::sync::OnceLock::new();
    BUILT_IN.get_or_init(|| Config { table: validate::defaults(), diagnostics: Diagnostics::new(), secret_values: SecretValues::default() })
}

#[cfg(test)]
pub fn from_str_for_test(text: &str) -> Config {
    let mut diags = Diagnostics::new();
    let path = Path::new("<test>");
    let parsed = load::parse_str(Layer::Project, path, text, &mut diags)
        .map(|parsed| parsed.table)
        .unwrap_or_default();
    let mut table = Table::new();
    merge::merge_table(&mut table, parsed, "", &mut diags);
    validate::validate(&mut table, schema::ROOT, &mut diags);
    assert!(
        !diags.has_fatal(),
        "test config does not load: {}",
        LoadError { diagnostics: diags }
    );
    Config {
        table,
        diagnostics: Diagnostics::new(),
        secret_values: SecretValues::default(),
    }
}

#[derive(Clone, Debug)]
pub struct LoadError {
    pub diagnostics: Diagnostics,
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for d in self.diagnostics.items() {
            writeln!(f, "{d}")?;
        }
        Ok(())
    }
}

impl std::error::Error for LoadError {}

impl LoadError {
    pub(crate) fn from_lookup(why: String) -> Self {
        let mut diagnostics = Diagnostics::new();
        diagnostics.fatal(why);
        Self { diagnostics }
    }
}

const SYSTEM_ONLY: &[(&str, &str)] = &[
    (
        "file_permissions",
        "it sets the mode every account's files on this machine are written at",
    ),
    (
        "data_root",
        "it decides where the Resolute home is, and the home is found before any user \
         configuration can be read",
    ),
];

pub fn read_from_the_system_layer_only(key: &str) -> Option<&'static str> {
    SYSTEM_ONLY.iter().find(|(held, _)| *held == key).map(|(_, because)| *because)
}

fn hold_a_project_layer(incoming: &mut Table, operator: &Table, at: &Path, home: &Path, diags: &mut Diagnostics) {
    merge::hold_the_project_layer(incoming, at, diags);
    merge::hold_a_project_to_tightening(incoming, operator, at, home, diags);
}

pub fn what_a_project_layer_keeps(paths: &load::Paths, at: &Path, mut incoming: Table) -> Table {
    let mut diags = Diagnostics::new();
    let files = Layer::OPERATOR_LAYERS.into_iter().filter_map(|layer| paths.config(layer).map(|path| (layer, path))).collect::<Vec<_>>();
    let mut operator = Table::new();
    for parsed in load::load_layers_from(paths, &files, &mut diags) {
        merge::merge_table(&mut operator, parsed.table, "", &mut diags);
    }
    hold_a_project_layer(&mut incoming, &operator, at, &paths.user_dir, &mut diags);
    incoming
}

pub fn load(paths: &load::Paths) -> Result<Config, LoadError> {
    let files = Layer::FILE_LAYERS.into_iter().filter_map(|layer| paths.config(layer).map(|path| (layer, path))).collect::<Vec<_>>();
    load_from_files(paths, &files)
}

fn load_from_files(paths: &load::Paths, files: &[(Layer, std::path::PathBuf)]) -> Result<Config, LoadError> {
    let mut diags = Diagnostics::new();

    let layers = load::load_layers_from(paths, files, &mut diags);
    let held_by_the_operator: Vec<&Path> = layers
        .iter()
        .filter(|parsed| parsed.layer != Layer::Project)
        .map(|parsed| parsed.path.as_path())
        .collect();
    let mut table = Table::new();
    for parsed in &layers {
        let mut incoming = parsed.table.clone();
        if parsed.layer == Layer::Project && !held_by_the_operator.contains(&parsed.path.as_path())
        {
            hold_a_project_layer(&mut incoming, &table, &parsed.path, &paths.user_dir, &mut diags);
        }
        merge::merge_table(&mut table, incoming, "", &mut diags);
    }

    let mut secret_values = Vec::new();
    let mut secrets_table = Table::new();
    if let Some(entry) = value::get(&table, "secrets")
        && let value::Node::Table(inline) = &entry.node
    {
        crate::sandbox::redaction::every_string_in(inline, "secrets", &mut secret_values);
        merge::merge_table(&mut secrets_table, inline.clone(), "", &mut diags);
    }
    for layer in Layer::OPERATOR_LAYERS {
        let declared = layers
            .iter()
            .find(|p| p.layer == layer)
            .and_then(|p| value::get(&p.table, "secrets_file"))
            .and_then(|e| e.node.as_str());
        if let Some(secrets) = load::load_secret_layer_at(layer, declared, paths, files.iter().find(|(held, _)| *held == layer).map(|(_, path)| path.as_path()), &mut diags) {
            crate::sandbox::redaction::every_string_in(&secrets.table, "secrets", &mut secret_values);
            merge::merge_table(&mut secrets_table, secrets.table, "", &mut diags);
        }
    }
    secrets::resolve_secret_refs(&mut table, &secrets_table, &mut diags);

    secrets::resolve_env_refs(&mut table, &mut diags);

    for (key, because) in SYSTEM_ONLY {
        let set_elsewhere = table.get(*key).filter(|entry| {
            !matches!(entry.origin.layer, value::Layer::System | value::Layer::Default)
        });
        if let Some(entry) = set_elsewhere {
            diags.warn(format!(
                "`{key}` is read from the system configuration only, because {because}. \
                 The value in {} is not used; set it in /etc/resolute/config.toml.",
                entry.origin.describe()
            ));
            table.remove(*key);
        }
    }

    validate::validate(&mut table, schema::ROOT, &mut diags);

    for (path, value) in crate::sandbox::redaction::configured_secret_values(&table) {
        if crate::sandbox::redaction::too_short_to_isolate(&value) {
            diags.warn(crate::sandbox::redaction::collision_warning(&path, &value));
        }
    }

    validate::validate_loaded(&table, &paths.user_dir, &mut diags);
    let mut config = Config {
        table,
        diagnostics: diags,
        secret_values: SecretValues(secret_values),
    };
    let redactor = crate::sandbox::redaction::from_config(Some(&config));
    config.diagnostics.redact_with(&redactor);
    if config.diagnostics.has_fatal() {
        return Err(LoadError { diagnostics: config.diagnostics });
    }
    Ok(config)
}

thread_local! {
    static LAST_LOAD_ERROR: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

pub fn secrets_file_for(home: &Path) -> std::path::PathBuf {
    let declared = load::declared_secrets_file(&home.join(load::CONFIG_FILE)).unwrap_or(None);
    load::secrets_path(home, declared.as_deref())
}

pub fn load_for_the_daemon(user_dir: &Path) -> Result<Config, LoadError> {
    load(&load::Paths::for_the_daemon(user_dir))
}

pub fn load_for_cwd(cwd: &Path) -> Result<Config, LoadError> {
    let paths = match crate::storage::Layout::held_by_this_process() {
        Some(held) => Ok(load::Paths::discover_under(held.root(), cwd)),
        None => load::Paths::try_discover(std::env::var_os("HOME").map(std::path::PathBuf::from).as_deref(), cwd),
    };
    let loaded = paths.map_err(LoadError::from_lookup).and_then(|paths| load(&paths));
    LAST_LOAD_ERROR.with(|last| {
        let mut last = last.borrow_mut();
        match &loaded {
            Ok(_) => *last = None,
            Err(error) => {
                let message = error.to_string();
                if last.as_ref() != Some(&message) {
                    eprint!("{message}");
                    *last = Some(message);
                }
            }
        }
    });
    loaded
}

pub fn render_show(config: &Config) -> String {
    let mut out = String::new();
    render_table(config.table(), "", &mut out, &crate::sandbox::redaction::from_config(Some(config)));
    out
}

pub fn settings_document(config: &Config) -> serde_json::Value {
    let mut rows = Vec::new();
    settings_rows(config.table(), "", &mut rows, &crate::sandbox::redaction::from_config(Some(config)));
    serde_json::json!({ "settings": rows })
}

fn settings_rows(table: &Table, prefix: &str, rows: &mut Vec<serde_json::Value>, redactor: &crate::sandbox::redaction::Redactor) {
    for (key, entry) in table {
        let path = merge::join(prefix, key);
        if let value::Node::Table(inner) = &entry.node {
            settings_rows(inner, &path, rows, redactor);
            continue;
        }
        let value = displayed_value(&path, key, entry, redactor);
        rows.push(serde_json::json!({
            "key": path,
            "value": value,
            "layer": entry.origin.layer.to_string(),
            "file": entry.origin.file.as_ref().map(|file| file.display().to_string()),
        }));
    }
}

fn written_json(value: &toml_edit::Value, redactor: &crate::sandbox::redaction::Redactor) -> Option<serde_json::Value> {
    match value {
        toml_edit::Value::String(value) => {
            let value = value.value();
            Some(if value.starts_with(secrets::SECRETS_PREFIX) || value.starts_with("${") { value.clone() } else { redactor.redact(value).0 }.into())
        },
        toml_edit::Value::Integer(value) => Some((*value.value()).into()),
        toml_edit::Value::Float(value) => Some((*value.value()).into()),
        toml_edit::Value::Boolean(value) => Some((*value.value()).into()),
        toml_edit::Value::Datetime(value) => Some(value.value().to_string().into()),
        toml_edit::Value::Array(items) => items.iter().map(|value| written_json(value, redactor)).collect::<Option<Vec<_>>>().map(serde_json::Value::Array),
        toml_edit::Value::InlineTable(table) => table.iter().map(|(key, value)| Some((key.to_string(), written_json(value, redactor)?))).collect::<Option<serde_json::Map<_, _>>>().map(serde_json::Value::Object),
    }
}

pub fn shown_reference(node: &value::Node, named: &str) -> String {
    match node {
        value::Node::Array(_) => named.to_string(),
        _ => format!("\"{named}\""),
    }
}

pub fn displayed_value(path: &str, key: &str, entry: &Entry, redactor: &crate::sandbox::redaction::Redactor) -> serde_json::Value {
    if is_a_secret(path, key) || entry.reference.is_some() {
        match (entry.reference.as_deref(), entry.node.as_str()) {
            (Some(named), _) if matches!(entry.node, value::Node::Array(_)) => {
                named.parse::<toml_edit::Value>().ok().and_then(|value| written_json(&value, redactor)).unwrap_or_else(|| serde_json::Value::from(format!("[REDACTED:{path}]")))
            }
            (Some(named), _) => serde_json::Value::from(named),
            (None, Some("")) => serde_json::Value::from(""),
            _ => serde_json::Value::from(format!("[REDACTED:{path}]")),
        }
    } else {
        node_as_json(&entry.node, path, redactor)
    }
}

fn node_as_json(node: &value::Node, path: &str, redactor: &crate::sandbox::redaction::Redactor) -> serde_json::Value {
    match node {
        value::Node::Scalar(value::Scalar::String(s) | value::Scalar::Datetime(s)) => {
            serde_json::Value::from(redactor.redact(s).0)
        }
        value::Node::Scalar(value::Scalar::Integer(i)) => serde_json::Value::from(*i),
        value::Node::Scalar(value::Scalar::Float(f)) => serde_json::Value::from(*f),
        value::Node::Scalar(value::Scalar::Boolean(b)) => serde_json::Value::from(*b),
        value::Node::Array(items) => {
            serde_json::Value::Array(items.iter().map(|item| node_as_json(item, path, redactor)).collect())
        }
        value::Node::Table(inner) => serde_json::Value::Object(
            inner
                .iter()
                .map(|(key, entry)| {
                    let inner_path = merge::join(path, key);
                    let shown = match is_a_secret(&inner_path, key) {
                        true => serde_json::Value::from(format!("[REDACTED:{inner_path}]")),
                        false => node_as_json(&entry.node, &inner_path, redactor),
                    };
                    (key.clone(), shown)
                })
                .collect(),
        ),
    }
}

pub fn configured_secret_keys(config: &Config) -> Vec<String> {
    let mut out = Vec::new();
    collect_secret_keys(config.table(), "", &mut out);
    out.sort();
    out
}

fn collect_secret_keys(table: &Table, prefix: &str, out: &mut Vec<String>) {
    for (key, entry) in table {
        let path = merge::join(prefix, key);
        match &entry.node {
            value::Node::Table(inner) => collect_secret_keys(inner, &path, out),
            node => {
                let set = node.as_str().is_none_or(|value| !value.trim().is_empty());
                if is_a_secret(&path, key) && set {
                    out.push(path);
                }
            }
        }
    }
}

pub const SECRETS_TABLE: &str = "secrets";

pub fn is_a_secret(path: &str, leaf: &str) -> bool {
    if matches!(schema::declared_type(path), Some(schema::Ty::Int { .. } | schema::Ty::Float | schema::Ty::Bool)) { return false; }
    path == SECRETS_TABLE || path.starts_with(&format!("{SECRETS_TABLE}.")) || is_secret_key(leaf)
}

pub fn is_secret_key(leaf: &str) -> bool {
    let leaf = leaf.to_ascii_lowercase();
    if leaf == "secrets_file" {
        return false;
    }
    ["api_key", "token", "password", "secret"]
        .iter()
        .any(|marker| leaf.contains(marker))
}

fn render_table(table: &Table, prefix: &str, out: &mut String, redactor: &crate::sandbox::redaction::Redactor) {
    for (key, entry) in table {
        let path = merge::join(prefix, key);
        match &entry.node {
            value::Node::Table(inner) => render_table(inner, &path, out, redactor),
            node => {
                let source = match entry.origin.layer {
                    Layer::Default => "default".to_string(),
                    layer => match &entry.origin.file {
                        Some(file) => format!("{layer} ({})", file.display()),
                        None => layer.to_string(),
                    },
                };
                let rendered = if is_a_secret(&path, key) || entry.reference.is_some() {
                    match (entry.reference.as_deref(), node.as_str()) {
                        (Some(named), _) => shown_reference(node, named),
                        (None, Some("")) => "\"\"".to_string(),
                        _ => format!("\"[REDACTED:{path}]\""),
                    }
                } else {
                    redactor.redact(&node.render()).0
                };
                out.push_str(&format!("{path} = {rendered}  # {source}\n"));
            }
        }
    }
}

pub mod limits {
    fn int_or(config: Option<&super::Config>, key: &str, fallback: u64) -> u64 {
        config
            .and_then(|c| c.written_in_a_layer(&format!("limits.{key}")))
            .and_then(|entry| entry.node.as_integer())
            .and_then(|n| u64::try_from(n).ok())
            .filter(|n| *n > 0)
            .unwrap_or(fallback)
    }

    pub fn container_build_timeout_secs(config: Option<&super::Config>) -> u64 {
        int_or(config, "container_build_timeout_secs", 0)
    }

    pub fn container_action_timeout_secs(config: Option<&super::Config>) -> u64 {
        int_or(config, "container_action_timeout_secs", 0)
    }
}

#[cfg(test)]
mod written_tests {
    #[test]
    fn a_written_list_keeps_references_and_holds_back_known_literal_secrets() {
        let began = std::time::Instant::now();
        let root = crate::storage::scratch::root().join(format!("settings-mixed-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("config.toml"), "[mcp.servers.gh]\ncommand = \"/bin/true\"\nauto_connect = false\nargs = [\"q7z!x2\", \"secrets:key\"]\n").unwrap();
        std::fs::write(root.join("secrets.toml"), "key = \"q7z!x2\"\n").unwrap();
        std::fs::set_permissions(root.join("secrets.toml"), std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let config = super::load_for_the_daemon(&root).unwrap();
        let document = super::settings_document(&config);
        let value = document["settings"].as_array().unwrap().iter().find(|row| row["key"] == "mcp.servers.gh.args").unwrap()["value"].clone();
        std::fs::remove_dir_all(&root).unwrap();
        eprintln!("Written mixed credential list measured in {:?}", began.elapsed());
        assert!(value.is_array() && value[1] == "secrets:key" && !document.to_string().contains("q7z!x2"), "{value}");
    }


    #[test]
    fn settings_keep_a_written_reference_list_as_an_array() {
        let began = std::time::Instant::now();
        let root = crate::storage::scratch::root().join(format!("settings-list-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("config.toml"), "[mcp.servers.gh]\ncommand = \"/bin/true\"\nauto_connect = false\nargs = [\"--token\", \"secrets:key\"]\n").unwrap();
        std::fs::write(root.join("secrets.toml"), "key = \"q7z!x2\"\n").unwrap();
        std::fs::set_permissions(root.join("secrets.toml"), std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let config = super::load_for_the_daemon(&root).unwrap();
        let document = super::settings_document(&config);
        let value = document["settings"].as_array().unwrap().iter().find(|row| row["key"] == "mcp.servers.gh.args").unwrap()["value"].clone();
        std::fs::remove_dir_all(&root).unwrap();
        eprintln!("Settings list shape measured in {:?}", began.elapsed());
        assert_eq!(value, serde_json::json!(["--token", "secrets:key"]));
        assert!(!document.to_string().contains("q7z!x2"));
    }
    #[test]
    fn a_value_nobody_wrote_is_not_reported_as_written() {
        let silent = crate::config::from_str_for_test("sandbox = true\n");
        assert!(silent.get("session_retention_days").is_some(), "the default is not filled, so this proves nothing");
        assert!(silent.written_in_a_layer("session_retention_days").is_none(), "a built-in default read as the operator's");
        let written = crate::config::from_str_for_test("session_retention_days = 2\n");
        assert_eq!(written.written_in_a_layer("session_retention_days").and_then(|e| e.node.as_integer()), Some(2));
    }
}

#[cfg(test)]
mod unresolved_home_diagnostics {
    #[test]
    fn a_home_lookup_failure_loading_config_is_an_error() {
        let why = "Account lookup unavailable. The operator sets HOME or repairs getent before retrying.";
        let result = crate::storage::with_operator_lookup_failure(why, || std::panic::catch_unwind(|| super::load_for_cwd(std::path::Path::new("/unused"))));
        let error = result.expect("config loading unwound instead of refusing").unwrap_err();
        assert!(error.to_string().contains(why));
        let root = crate::storage::scratch::root().join(format!("config-held-{}", crate::session::live::new_id()));
        let _held = crate::storage::Layout::hold_for_this_thread(&root);
        crate::storage::with_operator_lookup_failure(why, || {
            let paths = super::load::Paths::discover_under(&root, &root);
            assert_eq!(super::load_for_cwd(&root).is_ok(), super::load(&paths).is_ok());
        });
    }
}

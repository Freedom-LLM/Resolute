use std::path::{Path, PathBuf};

use toml_edit::{Document, Item, Value as TomlValue};

use super::diag::Diagnostics;
use super::value::{Entry, Layer, Node, Origin, Scalar, Table};

pub const SYSTEM_DIR: &str = "/etc/resolute";
pub const CONFIG_FILE: &str = "config.toml";
pub const SECRETS_FILE: &str = "secrets.toml";

pub const CONFIG_OVERRIDE_VAR: &str = "RESOLUTE_CONFIG";

pub fn config_named_elsewhere_than(own: &Path) -> Option<std::path::PathBuf> {
    let named = std::env::var_os(CONFIG_OVERRIDE_VAR).filter(|named| !named.is_empty()).map(std::path::PathBuf::from)?;
    let settled = |path: &Path| {
        std::fs::canonicalize(path).ok().or_else(|| {
            let folder = std::fs::canonicalize(path.parent()?).ok()?;
            Some(folder.join(path.file_name()?))
        })
    };
    let same_file = matches!((settled(&named), settled(own)), (Some(named), Some(own)) if named == own);
    (!same_file).then_some(named)
}

pub fn setup_refused_under_another_config(writes: &std::path::Path, named: &std::path::Path) -> String {
    format!(
        "setup writes the data root's own config, `{}`, and `--config` (or RESOLUTE_CONFIG) names another file, `{}`",
        writes.display(),
        named.display()
    )
}

pub fn system_data_root() -> Option<PathBuf> {
    static WARNED: std::sync::Once = std::sync::Once::new();
    match system_data_root_in(Path::new(SYSTEM_DIR)) {
        Ok(root) => root,
        Err(why) => {
            WARNED.call_once(|| {
                crate::output::tell_whoever_acted(&format!(
                    "warning: {why}, so any `data_root` it names is not known, and the \
                     home used here is the one chosen without it. Make it readable and \
                     valid so every command and the daemon use the same home."
                ))
            });
            None
        }
    }
}

pub fn system_data_root_in(dir: &Path) -> Result<Option<PathBuf>, String> {
    let path = dir.join(CONFIG_FILE);
    let text = match crate::storage::atomic::read_regular_text(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("{} could not be read ({err})", path.display())),
    };
    let doc = Document::parse(&text).map_err(|err| {
        format!(
            "{} is not valid TOML ({})",
            path.display(),
            first_line(&err.to_string())
        )
    })?;
    let value = doc
        .as_table()
        .get("data_root")
        .and_then(|item| item.as_str())
        .map(str::trim)
        .unwrap_or_default();
    Ok((!value.is_empty()).then(|| PathBuf::from(value)))
}

pub const PROJECT_DIR: &str = ".resolute";

pub fn nearest_project(cwd: &Path, data_root: &Path) -> PathBuf {
    let account_home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from);
    crate::projects::identity::nearest_held(data_root, cwd, account_home.as_deref()).unwrap_or_else(|| cwd.to_path_buf())
}

#[derive(Clone, Debug)]
pub struct Paths {
    pub system_dir: PathBuf,
    pub user_dir: PathBuf,
    pub project_dir: PathBuf,
}

pub fn user_layer_file(home: &Path) -> PathBuf {
    Paths::for_the_daemon(home)
        .config(Layer::User)
        .unwrap_or_else(|| home.join(CONFIG_FILE))
}

impl Paths {
    pub fn discover(home: Option<&Path>, cwd: &Path) -> Self {
        Self::try_discover(home, cwd).unwrap_or_else(|why| panic!("{why}"))
    }

    pub fn try_discover(home: Option<&Path>, cwd: &Path) -> Result<Self, String> {
        let user_dir = crate::storage::Layout::try_resolve(
            std::env::var_os("RESOLUTE_HOME")
                .map(PathBuf::from)
                .as_deref(),
            system_data_root().as_deref(),
            home,
        )?
        .root()
        .to_path_buf();

        Ok(Self::discover_under(&user_dir, cwd))
    }

    pub fn discover_under(user_dir: &Path, cwd: &Path) -> Self {
        Paths {
            system_dir: PathBuf::from(SYSTEM_DIR),
            project_dir: nearest_project(cwd, user_dir).join(PROJECT_DIR),
            user_dir: user_dir.to_path_buf(),
        }
    }

    pub fn for_the_daemon(user_dir: &Path) -> Self {
        Paths {
            system_dir: PathBuf::from(SYSTEM_DIR),
            user_dir: user_dir.to_path_buf(),
            project_dir: user_dir.to_path_buf(),
        }
    }

    pub fn dir(&self, layer: Layer) -> Option<&Path> {
        match layer {
            Layer::System => Some(&self.system_dir),
            Layer::User => Some(&self.user_dir),
            Layer::Project => (self.project_dir != self.user_dir).then_some(&self.project_dir),
            Layer::Default => None,
        }
    }

    pub fn config(&self, layer: Layer) -> Option<PathBuf> {
        if layer == Layer::User
            && let Some(path) = std::env::var_os(CONFIG_OVERRIDE_VAR)
            && !path.is_empty()
        {
            return Some(PathBuf::from(path));
        }
        self.dir(layer).map(|d| d.join(CONFIG_FILE))
    }

    pub fn secrets(&self, layer: Layer) -> Option<PathBuf> {
        let dir = self.dir(layer)?;
        let declared = self
            .config(layer)
            .and_then(|config| declared_secrets_file(&config).unwrap_or(None));
        Some(secrets_path(dir, declared.as_deref()))
    }
}

pub fn secrets_path(home: &Path, declared: Option<&str>) -> PathBuf {
    let Some(named) = declared.map(str::trim).filter(|named| !named.is_empty()) else {
        return home.join(SECRETS_FILE);
    };
    if named.starts_with("~/") {
        return expand_home(named);
    }
    home.join(named)
}

fn is_a_bare_name(named: &str) -> bool {
    !named.is_empty() && !named.starts_with('/') && !named.starts_with("~/")
}

pub fn declared_secrets_file(config: &Path) -> Result<Option<String>, String> {
    let text = match config_text(Layer::User, config) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("{} could not be read ({err})", config.display())),
    };
    let doc = Document::parse(&text).map_err(|err| {
        format!(
            "{} is not valid TOML ({})",
            config.display(),
            first_line(&err.to_string())
        )
    })?;
    let named = doc
        .as_table()
        .get("secrets_file")
        .and_then(|item| item.as_str())
        .map(str::trim)
        .unwrap_or_default();
    Ok((!named.is_empty()).then(|| named.to_string()))
}

pub(crate) fn load_store_locations(paths: &Paths) -> Result<super::Config, super::LoadError> {
    let mut table = Table::new();
    let mut diagnostics = Diagnostics::new();
    for layer in [Layer::System, Layer::User] {
        let Some(path) = paths.config(layer) else { continue };
        let text = match crate::storage::atomic::read_regular_text(&path) {
            Ok(text) => text,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => continue,
            Err(why) => {
                diagnostics.fatal(format!("{} could not be read ({why})", path.display()));
                continue;
            }
        };
        let document = match Document::parse(&text) {
            Ok(document) => document,
            Err(why) => {
                diagnostics.fatal(format!("{} is not valid TOML ({})", path.display(), first_line(&why.to_string())));
                continue;
            }
        };
        let lines = LineIndex::new(&text);
        let mut declared = Table::new();
        if let Some(item) = document.as_table().get("stores")
            && let Some(node) = convert_item(item, layer, &path, &lines)
        {
            declared.insert("stores".to_string(), Entry::new(node, Origin::in_file(layer, path.clone(), 1)));
        }
        if let Some(item) = document.as_table().get(super::merge::UNSET_KEY)
            && let Some(Node::Array(mut items)) = convert_item(item, layer, &path, &lines)
        {
            items.retain(|item| item.as_str().is_some_and(|key| key == "stores" || key.starts_with("stores.")));
            declared.insert(super::merge::UNSET_KEY.to_string(), Entry::new(Node::Array(items), Origin::in_file(layer, path, 1)));
        }
        super::merge::merge_table(&mut table, declared, "", &mut diagnostics);
    }
    super::secrets::resolve_env_refs(&mut table, &mut diagnostics);
    if let Some(stores) = table.get("stores").and_then(|entry| entry.node.as_table()) {
        for (key, entry) in stores {
            if entry.node.as_str().is_some_and(|raw| raw.starts_with(super::secrets::SECRETS_PREFIX)) {
                let file = entry.origin.file.as_ref().map(|path| path.display().to_string()).unwrap_or_else(|| paths.user_dir.join(CONFIG_FILE).display().to_string());
                diagnostics.fatal(format!("`stores.{key}` in {file} cannot use a secrets-file reference as a folder. Use a literal path or an environment reference instead."));
            }
        }
    }
    let stores = super::schema::ROOT.iter().find(|field| field.key == "stores").expect("store locations have a schema");
    super::validate::validate(&mut table, std::slice::from_ref(stores), &mut diagnostics);
    if diagnostics.has_fatal() {
        let invalid = table.get("stores").and_then(|entry| match (&entry.node, &stores.ty) {
            (Node::Table(values), super::schema::Ty::Table(fields)) => fields.iter().find_map(|field| {
                let value = values.get(field.key)?;
                (matches!(field.ty, super::schema::Ty::Str) && value.node.as_str().is_none()).then_some(&value.origin)
            }),
            _ => Some(&entry.origin),
        });
        if let Some(path) = invalid.and_then(|origin| origin.file.as_ref()) {
            diagnostics.fatal(format!("Repair the store declarations in {}.", path.display()));
        }
        return Err(super::LoadError { diagnostics });
    }
    Ok(super::Config { table, diagnostics, secret_values: super::SecretValues::default() })
}

#[allow(dead_code)]
pub struct ParsedLayer {
    pub layer: Layer,
    pub path: PathBuf,
    pub table: Table,
}

pub const CONFIG_FILE_MOST: u64 = 4 * 1024 * 1024;

fn config_text(layer: Layer, path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let follows = if layer == Layer::Project { libc::O_NOFOLLOW } else { 0 };
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | follows).open(path)
        .map_err(|err| if err.raw_os_error() == Some(libc::ELOOP) { std::io::Error::new(std::io::ErrorKind::InvalidData, "it is a symbolic link, and a project's settings file must be a regular file inside the project") } else { err })?;
    if !file.metadata()?.is_file() { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "it is not a regular file")); }
    let mut bytes = Vec::new();
    file.take(CONFIG_FILE_MOST + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > CONFIG_FILE_MOST { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("it is larger than {CONFIG_FILE_MOST} bytes"))); }
    String::from_utf8(bytes).map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "it is not UTF-8 text"))
}

pub fn parse_file(layer: Layer, path: &Path, diags: &mut Diagnostics) -> Option<ParsedLayer> {
    let text = match config_text(layer, path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            diags.fatal(format!(
                "Cannot read {layer} config at {}: {err}. Fix the file or its permissions and restart.",
                path.display()
            ));
            return None;
        }
    };

    parse_str(layer, path, &text, diags)
}

pub fn parse_str(
    layer: Layer,
    path: &Path,
    text: &str,
    diags: &mut Diagnostics,
) -> Option<ParsedLayer> {
    let doc = match Document::parse(text) {
        Ok(doc) => doc,
        Err(err) => {
            diags.fatal(format!(
                "Syntax error in {layer} config ({}): {}. Fix the file; a running daemon reads it again by itself for its schedules and new sessions, and needs a restart for its platform connectors and the dashboard.",
                path.display(),
                first_line(&err.to_string())
            ));
            return None;
        }
    };

    let lines = LineIndex::new(text);
    let mut table = Table::new();
    convert_table(doc.as_table(), layer, path, &lines, &mut table);

    Some(ParsedLayer {
        layer,
        path: path.to_path_buf(),
        table,
    })
}

fn convert_table(
    src: &toml_edit::Table,
    layer: Layer,
    path: &Path,
    lines: &LineIndex,
    out: &mut Table,
) {
    for (key, item) in src.iter() {
        let line = src
            .key(key)
            .and_then(|k| k.span())
            .map(|span| lines.line_of(span.start))
            .unwrap_or(1);
        let origin = Origin::in_file(layer, path.to_path_buf(), line);
        if let Some(node) = convert_item(item, layer, path, lines) {
            out.insert(key.to_string(), Entry::new(node, origin));
        }
    }
}

fn convert_item(item: &Item, layer: Layer, path: &Path, lines: &LineIndex) -> Option<Node> {
    match item {
        Item::Value(value) => Some(convert_value(value, layer, path, lines)),
        Item::Table(table) => {
            let mut out = Table::new();
            convert_table(table, layer, path, lines, &mut out);
            Some(Node::Table(out))
        }
        Item::ArrayOfTables(arr) => {
            let mut items = Vec::new();
            for table in arr.iter() {
                let mut out = Table::new();
                convert_table(table, layer, path, lines, &mut out);
                items.push(Node::Table(out));
            }
            Some(Node::Array(items))
        }
        Item::None => None,
    }
}

fn convert_value(value: &TomlValue, layer: Layer, path: &Path, lines: &LineIndex) -> Node {
    match value {
        TomlValue::String(s) => Node::Scalar(Scalar::String(s.value().clone())),
        TomlValue::Integer(i) => Node::Scalar(Scalar::Integer(*i.value())),
        TomlValue::Float(f) => Node::Scalar(Scalar::Float(*f.value())),
        TomlValue::Boolean(b) => Node::Scalar(Scalar::Boolean(*b.value())),
        TomlValue::Datetime(d) => Node::Scalar(Scalar::Datetime(d.value().to_string())),
        TomlValue::Array(arr) => Node::Array(
            arr.iter()
                .map(|v| convert_value(v, layer, path, lines))
                .collect(),
        ),
        TomlValue::InlineTable(t) => {
            let mut out = Table::new();
            for (key, v) in t.iter() {
                let line = t
                    .key(key)
                    .and_then(|k| k.span())
                    .map(|span| lines.line_of(span.start))
                    .unwrap_or(1);
                out.insert(
                    key.to_string(),
                    Entry::new(
                        convert_value(v, layer, path, lines),
                        Origin::in_file(layer, path.to_path_buf(), line),
                    ),
                );
            }
            Node::Table(out)
        }
    }
}

pub struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    pub fn new(text: &str) -> Self {
        let mut starts = vec![0usize];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                starts.push(i + 1);
            }
        }
        LineIndex { starts }
    }

    pub fn line_of(&self, offset: usize) -> usize {
        match self.starts.binary_search(&offset) {
            Ok(i) => i + 1,
            Err(i) => i,
        }
    }
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or(s).trim().to_string()
}

pub(crate) fn load_layers_from(paths: &Paths, files: &[(Layer, PathBuf)], diags: &mut Diagnostics) -> Vec<ParsedLayer> {
    let mut out = Vec::new();
    for (layer, path) in files {
        if let Some(parsed) = parse_file(*layer, path, diags) { out.push(parsed); }
        if *layer == Layer::User && let Some(mail) = load_mail_layer(paths, diags) { out.push(mail); }
    }
    out
}

pub fn load_secret_layer(
    layer: Layer,
    declared: Option<&str>,
    paths: &Paths,
    diags: &mut Diagnostics,
) -> Option<ParsedLayer> {
    load_secret_layer_at(layer, declared, paths, paths.config(layer).as_deref(), diags)
}

pub(crate) fn load_secret_layer_at(
    layer: Layer,
    declared: Option<&str>,
    paths: &Paths,
    config: Option<&Path>,
    diags: &mut Diagnostics,
) -> Option<ParsedLayer> {
    let path = secrets_path(paths.dir(layer)?, declared);
    if let Some(named) = declared.map(str::trim).filter(|named| is_a_bare_name(named))
        && let Some(config) = config.filter(|config| config.parent() != paths.dir(layer))
    {
        diags.fatal(format!(
            "`secrets_file = \"{named}\"` in {} is a bare name, and that configuration is not \
             in Resolute's home, so which directory it means cannot be told. Nothing was read \
             from it. Write the full path: `secrets_file = \"{}\"` names the file a bare name \
             reads today.",
            config.display(),
            path.display()
        ));
        return None;
    }
    warn_if_readable_by_others(&path, diags);
    let parsed = parse_file(layer, &path, diags);
    if declared.is_some() && parsed.is_none() && !path.exists() {
        diags.warn(format!(
            "`secrets_file` names {}, which is not there, so nothing is read from it. \
             Create that file or change `secrets_file`.",
            path.display()
        ));
    }
    parsed
}

#[cfg(unix)]
fn warn_if_readable_by_others(path: &Path, diags: &mut Diagnostics) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 == 0 {
        return;
    }
    diags.warn(format!(
        "The secrets file {} is mode {mode:o} - readable by other accounts on \
         this machine. Tighten it with `chmod 600 {}`.",
        path.display(),
        path.display()
    ));
}

#[cfg(not(unix))]
fn warn_if_readable_by_others(_path: &Path, _diags: &mut Diagnostics) {}

pub fn expand_home(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    PathBuf::from(raw)
}

fn load_mail_layer(paths: &Paths, diags: &mut Diagnostics) -> Option<ParsedLayer> {
    let path = paths.user_dir.join("mail.json");
    let bytes = match crate::storage::atomic::read_regular(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => { diags.fatal(format!("Mail configuration could not be read. Fix {} or its permissions.", path.display())); return None; }
    };
    let document: serde_json::Map<String, serde_json::Value> = match serde_json::from_slice(&bytes) {
        Ok(document) => document,
        Err(_) => { diags.fatal(format!("Mail configuration is not a JSON object. Fix {}.", path.display())); return None; }
    };
    let mut table = Table::new();
    let origin = Origin { layer: Layer::User, file: Some(path.clone()), line: None };
    for (key, value) in document {
        if !crate::daemon::mail_config::accepts_mail_field(&key) {
            let secrets = paths.secrets(Layer::User).unwrap_or_else(|| paths.user_dir.join(SECRETS_FILE));
            diags.fatal(format!("Mail configuration contains an unsupported field. Remove unsupported fields from {} and remove agent_email_* entries from {}, then run `resolute config check` again.", path.display(), secrets.display()));
            continue;
        }
        let Some(raw) = value.as_str() else {
            diags.fatal(format!("Mail configuration field `{key}` must hold text. Fix {}.", path.display()));
            continue;
        };
        let (section, leaf) = key.split_once('.').unwrap();
        if crate::config::is_a_secret(&key, leaf) && !raw.starts_with(super::secrets::SECRETS_PREFIX) {
            diags.fatal(format!("Mail credential `{key}` must reference the secrets file. Fix {}.", path.display()));
            continue;
        }
        let scalar = match crate::daemon::settings::setting_for(&key, raw) {
            super::edit::Setting::Str(text) => Scalar::String(text),
            super::edit::Setting::Int(value) => Scalar::Integer(value),
            super::edit::Setting::Float(value) => Scalar::Float(value),
            super::edit::Setting::Bool(value) => Scalar::Boolean(value),
            super::edit::Setting::StrArray(_) => { diags.fatal(format!("Mail configuration field `{key}` holds a list, and a mail field holds one value. Fix {}.", path.display())); continue; }
        };
        let section = table.entry(section.to_string())
            .or_insert_with(|| Entry::new(Node::Table(Table::new()), origin.clone()));
        section.node.as_table_mut().unwrap().insert(leaf.to_string(), Entry::new(Node::Scalar(scalar), origin.clone()));
    }
    Some(ParsedLayer { layer: Layer::User, path, table })
}


#[cfg(test)]
mod secrets_permissions_tests {
    #[test]
    fn a_project_settings_file_that_is_not_a_plain_file_is_refused_without_reading_it() {
        let dir = crate::storage::scratch::root().join(format!("project-config-shapes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("fifo.toml");
        let made = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: mkfifo is given a NUL-terminated path this test owns.
        assert_eq!(unsafe { libc::mkfifo(made.as_ptr(), 0o600) }, 0, "the fixture could not make a fifo");
        let linked = dir.join("linked.toml");
        let outside = dir.join("outside.toml");
        std::fs::write(&outside, "[limits]\nmax_turns = 3\n").unwrap();
        std::os::unix::fs::symlink(&outside, &linked).unwrap();
        let large = dir.join("large.toml");
        std::fs::write(&large, format!("# {}\n", "x".repeat(CONFIG_FILE_MOST as usize + 1))).unwrap();
        for (path, said) in [(&fifo, "not a regular file"), (&linked, "symbolic link"), (&large, "larger than")] {
            let (sender, answer) = std::sync::mpsc::channel();
            let at = path.clone();
            std::thread::spawn(move || {
                let mut diags = Diagnostics::new();
                let parsed = parse_file(Layer::Project, &at, &mut diags);
                let _ = sender.send((parsed.is_some(), format!("{diags:?}")));
            });
            let (parsed, told) = answer.recv_timeout(std::time::Duration::from_secs(5)).unwrap_or_else(|_| panic!("reading {} as a project's settings did not return", path.display()));
            assert!(!parsed, "{} was read as a project's settings", path.display());
            assert!(told.contains(said), "{} was refused without saying why: {told}", path.display());
        }
        let (sender, answer) = std::sync::mpsc::channel();
        let at = fifo.clone();
        std::thread::spawn(move || { let _ = sender.send(declared_secrets_file(&at).is_err()); });
        assert!(answer.recv_timeout(std::time::Duration::from_secs(5)).expect("looking for a declared secrets file in a fifo did not return"), "a fifo was read for a declared secrets file");
        let mut diags = Diagnostics::new();
        assert!(parse_file(Layer::User, &linked, &mut diags).is_some(), "the owner's own settings file may be a link, and it was refused: {diags:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_discovery_preserves_layers_unset_and_derived_results() {
        let base = crate::storage::scratch::root().join(format!("store-location-layers-{}", std::process::id()));
        let system = base.join("system");
        let user = base.join("user");
        std::fs::create_dir_all(&system).unwrap();
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(user.join(SECRETS_FILE)).unwrap();
        std::fs::write(system.join(CONFIG_FILE), "[stores]\nnotes = \"system-notes\"\n").unwrap();
        let paths = Paths { system_dir: system, user_dir: user.clone(), project_dir: user.clone() };
        let layout = crate::storage::Layout::at(&user);
        use crate::storage::stores::{Roots, Store};
        std::fs::write(user.join(CONFIG_FILE), "[daemon]\nsession_memory_budget_mb = 99999\n[stores]\nautomations = \"user-jobs\"\n").unwrap();
        let roots = Roots::resolve(&layout, &load_store_locations(&paths).unwrap());
        assert_eq!(roots.get(Store::Notes), user.join("system-notes"));
        assert_eq!(roots.get(Store::Automations), user.join("user-jobs"));
        assert_eq!(roots.results_root(), user.join("user-jobs/results"));
        std::fs::write(user.join(CONFIG_FILE), "[stores]\nunset = [\"notes\"]\nautomations = \"user-jobs\"\n").unwrap();
        let roots = Roots::resolve(&layout, &load_store_locations(&paths).unwrap());
        assert_eq!(roots.get(Store::Notes), user.join("notes"));
        std::fs::write(user.join(CONFIG_FILE), "unset = [\"stores\"]\n[stores]\nautomation_results = \"results\"\n").unwrap();
        let roots = Roots::resolve(&layout, &load_store_locations(&paths).unwrap());
        assert_eq!(roots.get(Store::Notes), user.join("notes"));
        assert_eq!(roots.get(Store::Automations), user.join("automations"));
        assert_eq!(roots.results_root(), user.join("results"));
        std::fs::remove_dir_all(base).unwrap();
    }

    use super::*;
    use crate::config::diag::Diagnostics;

    #[test]
    fn the_project_layer_is_the_nearest_directory_above_holding_a_project_and_never_the_data_root() {
        let base = crate::storage::scratch::root().join(format!(
            "resolute-nearest-project-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let outer = base.join("outer");
        let inner = outer.join("libs/inner");
        std::fs::create_dir_all(outer.join(PROJECT_DIR)).unwrap();
        std::fs::create_dir_all(inner.join(PROJECT_DIR)).unwrap();
        std::fs::create_dir_all(inner.join("src/deep")).unwrap();
        std::fs::create_dir_all(outer.join("docs")).unwrap();
        let data_root = base.join("holder").join(PROJECT_DIR);
        std::fs::create_dir_all(base.join("holder/work")).unwrap();
        std::fs::create_dir_all(&data_root).unwrap();
        let stray = inner.join("vendor/checkout");
        std::fs::create_dir_all(stray.join(PROJECT_DIR)).unwrap();
        std::fs::create_dir_all(stray.join("src")).unwrap();
        let outer = std::fs::canonicalize(&outer).unwrap();
        let inner = std::fs::canonicalize(&inner).unwrap();
        crate::projects::identity::listed_as(&data_root, &outer).unwrap();
        crate::projects::identity::listed_as(&data_root, &inner).unwrap();

        let from_deep = nearest_project(&inner.join("src/deep"), &data_root);
        let from_docs = nearest_project(&outer.join("docs"), &data_root);
        let below_a_stray = nearest_project(&stray.join("src"), &data_root);
        let under_the_data_root = nearest_project(&base.join("holder/work"), &data_root);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(from_deep, inner, "a subdirectory did not find the nearest project above it");
        assert_eq!(from_docs, outer, "a subdirectory did not find its project above it");
        assert_eq!(below_a_stray, inner, "a `.resolute` folder Resolute holds no id for took the session away from the project above it");
        assert_eq!(
            under_the_data_root,
            base.join("holder/work"),
            "the data root's own directory was taken for a project"
        );
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "secrets-mode-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn warned_at(mode: u32, tag: &str) -> Vec<String> {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch(tag);
        let path = dir.join("secrets.toml");
        std::fs::write(&path, "[x]\napi_key = \"v\"\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        let mut diags = Diagnostics::new();
        warn_if_readable_by_others(&path, &mut diags);
        let out = diags
            .warnings()
            .filter(|d| d.message.contains("secrets file"))
            .map(|d| d.message.clone())
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    #[test]
    fn a_secrets_file_others_can_read_is_reported() {
        assert_eq!(warned_at(0o644, "world").len(), 1, "world-readable");
        assert_eq!(warned_at(0o640, "group").len(), 1, "group-readable");
        assert_eq!(warned_at(0o604, "otheronly").len(), 1, "other-readable");
    }

    #[test]
    fn an_owner_only_secrets_file_is_not_reported() {
        assert!(warned_at(0o600, "owner").is_empty());
        assert!(warned_at(0o400, "readonly").is_empty());
    }

    #[test]
    fn an_absent_secrets_file_says_nothing() {
        let dir = scratch("absent");
        let mut diags = Diagnostics::new();
        warn_if_readable_by_others(&dir.join("nothing-here.toml"), &mut diags);
        assert!(diags.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_to_no_entries_only_when_there_are_none() {
        let path = std::path::Path::new("probe.toml");
        let entries = |text: &str| {
            let mut diags = Diagnostics::new();
            parse_str(Layer::User, path, text, &mut diags).map(|p| p.table.len())
        };

        assert_eq!(entries("# only a comment\n"), Some(0));
        assert_eq!(entries("\n\n   \n"), Some(0));
        assert_eq!(entries(""), Some(0));

        assert_eq!(entries("default_mode = \"rebel\"\n"), Some(1));
        assert_eq!(entries("not_a_real_key = 1\n"), Some(1));
        assert_eq!(entries("[nosuchsection]\n"), Some(1));
        assert_eq!(entries("[[nosucharray]]\n"), Some(1));
        assert_eq!(entries("a.b = 1\n"), Some(1));

        assert_eq!(entries("default_mode: rebel\n"), None);
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn system_root_configuration_refuses_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(br#"data_root = "data"
"#, |path| {
            crate::storage::atomic::regular_file_tests::relocated(path, &path.parent().unwrap().join(CONFIG_FILE), || {
                assert_eq!(system_data_root_in(path.parent().unwrap())?, Some(std::path::PathBuf::from("data")));
                Ok(())
            })
        });
    }

    #[test]
    fn store_location_configuration_refuses_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"", |path, fifo| {
            let root = path.parent().unwrap();
            let paths = Paths { system_dir: root.join("system"), user_dir: root.join("user"), project_dir: root.join("project") };
            let target = paths.config(Layer::User).unwrap();
            crate::storage::atomic::regular_file_tests::relocated(path, &target, || {
                assert_eq!(load_store_locations(&paths).is_err(), fifo);
                Ok(())
            }).unwrap();
        });
    }

    #[test]
    fn mail_layers_finish_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"{}", |path, fifo| {
            let root = path.parent().unwrap();
            let paths = Paths { system_dir: root.join("system"), user_dir: root.join("user"), project_dir: root.join("project") };
            let mut diagnostics = Diagnostics::new();
            crate::storage::atomic::regular_file_tests::relocated(path, &paths.user_dir.join("mail.json"), || {
                assert_eq!(load_mail_layer(&paths, &mut diagnostics).is_some(), !fifo);
                assert_eq!(diagnostics.has_fatal(), fifo);
                Ok(())
            }).unwrap();
        });
    }
}

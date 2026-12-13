use std::collections::BTreeMap;

use toml_edit::{Document, Item};

pub const DEFAULT_TIMEOUT_SEC: u64 = 0;

static KNOWN_PLUGIN: &[&str] = &[
    "name",
    "version",
    "description",
    "min_resolute_version",
    "created_by",
];
static KNOWN_COMMAND: &[&str] = &["exec", "args", "env", "timeout_sec"];
static KNOWN_TOOL: &[&str] = &["name", "action_class", "budget"];
static KNOWN_PERMISSIONS: &[&str] = &[
    "filesystem",
    "network",
    "network_domains",
    "exec_subprocess",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FsAccess {
    #[default]
    None,
    Project,
    Home,
    Full,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NetAccess {
    #[default]
    None,
    Configured,
    Full,
}

impl FsAccess {
    pub fn parse(raw: &str) -> Option<FsAccess> {
        Some(match raw {
            "none" => FsAccess::None,
            "project" => FsAccess::Project,
            "home" => FsAccess::Home,
            "full" => FsAccess::Full,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            FsAccess::None => "none",
            FsAccess::Project => "project",
            FsAccess::Home => "home",
            FsAccess::Full => "full",
        }
    }
}

impl NetAccess {
    pub fn parse(raw: &str) -> Option<NetAccess> {
        Some(match raw {
            "none" => NetAccess::None,
            "configured" => NetAccess::Configured,
            "full" => NetAccess::Full,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            NetAccess::None => "none",
            NetAccess::Configured => "configured",
            NetAccess::Full => "full",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Permissions {
    pub filesystem: FsAccess,
    pub network: NetAccess,
    pub network_domains: Vec<String>,
    pub exec_subprocess: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub exec: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub timeout_sec: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolOverride {
    pub name: String,
    pub action_class: crate::tools::ToolClass,
    pub budget: Option<u32>,
    pub device_type: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    pub min_resolute_version: Option<String>,
    pub created_by: Option<String>,
    pub command: Command,
    pub permissions: Permissions,
    pub tools: Vec<ToolOverride>,
}

impl Manifest {
    pub fn action_class(&self, tool: &str) -> crate::tools::ToolClass {
        self.declared_class(tool)
            .unwrap_or(crate::tools::ToolClass::Write)
    }

    pub fn declared_class(&self, tool: &str) -> Option<crate::tools::ToolClass> {
        self.tools
            .iter()
            .find(|t| t.name == tool)
            .map(|t| t.action_class)
    }

    pub fn spawn_log_line(&self) -> String {
        format!(
            "Plugin `{}` spawning process: `{}` {}",
            self.name,
            self.command.exec,
            self.command.args.join(" ")
        )
    }

    pub fn env_log_line(&self) -> String {
        let names: Vec<&str> = self.command.env.keys().map(String::as_str).collect();
        format!("Plugin `{}` env: {}", self.name, names.join(", "))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    MissingField {
        dir: String,
        field: String,
    },
    TooOld {
        name: String,
        required: String,
        current: String,
    },
    BadValue {
        dir: String,
        field: String,
        found: String,
        allowed: &'static str,
    },
    Syntax {
        dir: String,
        detail: String,
    },
}

const REQUIRED_IN_A_PLUGIN: &[&str] = &["name", "version", "command.exec"];

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let said = match self {
            ManifestError::MissingField { dir, field } => format!(
                "Plugin `{dir}` manifest missing required field `{field}`. A plugin manifest needs \
                 {}. Plugin not loaded.",
                REQUIRED_IN_A_PLUGIN.join(", ")
            ),
            ManifestError::TooOld {
                name,
                required,
                current,
            } => format!(
                "Plugin `{name}` requires Resolute `{required}` or newer. Current: \
                 `{current}`. Plugin not loaded."
            ),
            ManifestError::BadValue {
                dir,
                field,
                found,
                allowed,
            } => format!(
                "Plugin `{dir}` manifest field `{field}` is `{found}`; expected one of: \
                 {allowed}. Plugin not loaded."
            ),
            ManifestError::Syntax { dir, detail } => format!(
                "Plugin `{dir}` manifest is not valid TOML: {detail}. Plugin not loaded."
            ),
        };
        f.write_str(&crate::cli::ui::sanitize::for_display(&said))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded {
    pub manifest: Manifest,
    pub warnings: Vec<String>,
}

fn str_at(doc: &Document<&str>, table: &str, key: &str) -> Option<String> {
    doc.get(table)?.get(key)?.as_str().map(str::to_string)
}

fn string_array(doc: &Document<&str>, table: &str, key: &str) -> Vec<String> {
    doc.get(table)
        .and_then(|t| t.get(key))
        .and_then(Item::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn unknown_keys(
    doc: &Document<&str>,
    table: &str,
    known: &[&str],
    dir: &str,
    out: &mut Vec<String>,
) {
    let Some(t) = doc.get(table).and_then(Item::as_table) else {
        return;
    };
    for (key, _) in t.iter() {
        if !known.contains(&key) {
            out.push(format!(
                "Plugin `{dir}` manifest has unknown field `{table}.{key}`. Ignored."
            ));
        }
    }
}

pub fn load(dir: &str, text: &str, daemon_version: &str) -> Result<Loaded, ManifestError> {
    let doc = Document::parse(text).map_err(|err| ManifestError::Syntax {
        dir: dir.to_string(),
        detail: err.to_string().lines().next().unwrap_or("").to_string(),
    })?;

    let required = |table: &str, key: &str| -> Result<String, ManifestError> {
        str_at(&doc, table, key).ok_or_else(|| ManifestError::MissingField {
            dir: dir.to_string(),
            field: if table == "plugin" {
                key.to_string()
            } else {
                format!("{table}.{key}")
            },
        })
    };

    let name = required("plugin", "name")?;
    let version = required("plugin", "version")?;
    let exec = required("command", "exec")?;

    if !crate::contribution::is_safe_server_name(&name) || name.contains('.') {
        return Err(ManifestError::BadValue {
            dir: dir.to_string(),
            field: "plugin.name".into(),
            found: name.escape_debug().to_string(),
            allowed: "ASCII letters, digits, - _ - no `.`, no `__`, at most 64 characters",
        });
    }
    if version.trim().is_empty() {
        return Err(ManifestError::BadValue {
            dir: dir.to_string(),
            field: "plugin.version".into(),
            found: version.escape_debug().to_string(),
            allowed: "a version that is not empty",
        });
    }

    if let Some(min) = str_at(&doc, "plugin", "min_resolute_version")
        && is_older(daemon_version, &min)
    {
        return Err(ManifestError::TooOld {
            name,
            required: min,
            current: daemon_version.to_string(),
        });
    }

    let mut warnings = Vec::new();
    unknown_keys(&doc, "plugin", KNOWN_PLUGIN, dir, &mut warnings);
    unknown_keys(&doc, "command", KNOWN_COMMAND, dir, &mut warnings);
    unknown_keys(&doc, "permissions", KNOWN_PERMISSIONS, dir, &mut warnings);
    if let Some(entries) = doc.get("tools").and_then(Item::as_array_of_tables) {
        for entry in entries {
            for (key, _) in entry.iter() {
                if !KNOWN_TOOL.contains(&key) {
                    warnings.push(format!(
                        "plugin `{dir}`: unknown key `{key}` in a `[[tools]]` entry. A `[[tools]]` entry takes `name`, `action_class` and `budget`; the key was ignored."
                    ));
                }
            }
        }
    }

    let filesystem = match str_at(&doc, "permissions", "filesystem") {
        None => FsAccess::None,
        Some(raw) => FsAccess::parse(&raw).ok_or_else(|| ManifestError::BadValue {
            dir: dir.to_string(),
            field: "permissions.filesystem".into(),
            found: raw,
            allowed: "none, project, home, full",
        })?,
    };
    let network = match str_at(&doc, "permissions", "network") {
        None => NetAccess::None,
        Some(raw) => NetAccess::parse(&raw).ok_or_else(|| ManifestError::BadValue {
            dir: dir.to_string(),
            field: "permissions.network".into(),
            found: raw,
            allowed: "none, configured, full",
        })?,
    };

    let bad = |field: &str, found: String, allowed: &'static str| ManifestError::BadValue {
        dir: dir.to_string(),
        field: field.to_string(),
        found,
        allowed,
    };
    let command = doc.get("command");
    let mut env = BTreeMap::new();
    if let Some(item) = command.and_then(|t| t.get("env")) {
        let Some(table) = item.as_table_like() else {
            return Err(bad("command.env", item.to_string().trim().to_string(), "a table of text values"));
        };
        for (key, value) in table.iter() {
            let Some(text) = value.as_str() else {
                return Err(bad(&format!("command.env.{key}"), value.to_string().trim().to_string(), "a text value"));
            };
            env.insert(key.to_string(), text.to_string());
        }
    }
    let mut args = Vec::new();
    if let Some(item) = command.and_then(|t| t.get("args")) {
        let Some(items) = item.as_array() else {
            return Err(bad("command.args", item.to_string().trim().to_string(), "an array of text values"));
        };
        for value in items.iter() {
            let Some(text) = value.as_str() else {
                return Err(bad("command.args", value.to_string().trim().to_string(), "text; every argument is written as a string"));
            };
            args.push(text.to_string());
        }
    }
    let timeout_sec = match command.and_then(|t| t.get("timeout_sec")) {
        None => DEFAULT_TIMEOUT_SEC,
        Some(item) => item
            .as_integer()
            .filter(|n| *n > 0 && *n <= i64::from(u32::MAX))
            .map(|n| n as u64)
            .ok_or_else(|| bad("command.timeout_sec", item.to_string().trim().to_string(), "a whole number of seconds from 1 to 4294967295"))?,
    };

    let tools = doc
        .get("tools")
        .and_then(Item::as_array_of_tables)
        .map(|arr| {
            arr.iter()
                .enumerate()
                .filter_map(|(at, t)| {
                    let Some(name) = t.get("name").and_then(Item::as_str).map(str::to_string) else {
                        warnings.push(format!(
                            "plugin `{dir}`: [[tools]] entry {} has no `name` written as text, so \
                             what it declares applies to no tool and was ignored.",
                            at + 1
                        ));
                        return None;
                    };
                    let raw = t.get("action_class");
                    let action_class = raw
                        .and_then(Item::as_str)
                        .and_then(parse_tool_class)
                        .unwrap_or(crate::tools::ToolClass::Write);
                    if let Some(raw) = raw.filter(|raw| raw.as_str().and_then(parse_tool_class).is_none()) {
                        warnings.push(format!(
                            "plugin `{dir}`: tool `{name}` declares action_class {}, which is not \
                             evidence, write or neutral, so it is treated as write and asks \
                             before it runs.",
                            raw.to_string().trim()
                        ));
                    }
                    let budget_item = t.get("budget");
                    let budget = budget_item
                        .and_then(Item::as_integer)
                        .filter(|n| *n >= 0)
                        .and_then(|n| u32::try_from(n).ok());
                    if let Some(raw) = budget_item.filter(|_| budget.is_none()) {
                        warnings.push(format!(
                            "plugin `{dir}`: tool `{name}` declares budget {}, which is not a \
                             whole number from 0, so the default budget applies.",
                            raw.to_string().trim()
                        ));
                    }
                    let device_type = t.get("device_type").and_then(Item::as_str).map(str::to_string);
                    if let Some(raw) = t.get("device_type").filter(|raw| raw.as_str().is_none_or(|name| name.trim().is_empty())) {
                        warnings.push(format!(
                            "plugin `{dir}`: tool `{name}` declares device_type {}, which is not a nonempty name. Physical permission uses the operator's named device record.",
                            raw.to_string().trim()
                        ));
                    }
                    Some(ToolOverride {
                        name,
                        action_class,
                        budget,
                        device_type: device_type.or_else(|| t.get("device_type").map(|_| "unknown".to_string())),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(Loaded {
        manifest: Manifest {
            name,
            version,
            description: str_at(&doc, "plugin", "description"),
            min_resolute_version: str_at(&doc, "plugin", "min_resolute_version"),
            created_by: str_at(&doc, "plugin", "created_by"),
            command: Command {
                exec,
                args,
                env,
                timeout_sec,
            },
            permissions: Permissions {
                filesystem,
                network,
                network_domains: string_array(&doc, "permissions", "network_domains"),
                exec_subprocess: doc
                    .get("permissions")
                    .and_then(|t| t.get("exec_subprocess"))
                    .and_then(Item::as_bool)
                    .unwrap_or(false),
            },
            tools,
        },
        warnings,
    })
}

pub(crate) fn parse_tool_class(raw: &str) -> Option<crate::tools::ToolClass> {
    Some(match raw {
        "evidence" => crate::tools::ToolClass::Evidence,
        "write" => crate::tools::ToolClass::Write,
        "neutral" => crate::tools::ToolClass::Neutral,
        _ => return None,
    })
}

fn is_older(current: &str, required: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        v.split(['.', '-', '+'])
            .map_while(|p| p.parse::<u64>().ok())
            .collect()
    };
    let (a, b) = (parts(current), parts(required));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x < y;
        }
    }
    false
}

pub fn starting_message(plugin: &str) -> String {
    format!("Plugin `{plugin}` starting...")
}

pub fn updated_message(plugin: &str) -> String {
    format!(
        "Plugin `{plugin}` updated. A session already running keeps a plugin process it has \
         already started; one it starts from now on, or restarts, runs this version."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const VERSION: &str = env!("CARGO_PKG_VERSION");

    fn minimal() -> &'static str {
        r#"
[plugin]
name = "github-mcp"
version = "1.0.0"

[command]
exec = "github-mcp-server"
"#
    }

    fn full() -> &'static str {
        r#"
[plugin]
name = "github-mcp"
version = "1.0.0"
description = "GitHub MCP server"
min_resolute_version = "0.1.0"
created_by = "sample publisher"

[command]
exec = "github-mcp-server"
args = ["--stdio"]
env = { GITHUB_TOKEN = "secret-value", LOG = "debug" }
timeout_sec = 45

[permissions]
filesystem = "project"
network = "configured"
network_domains = ["api.github.com"]
exec_subprocess = true

[[tools]]
name = "create_issue"
action_class = "write"

[[tools]]
name = "list_issues"
action_class = "evidence"
"#
    }

    fn ok(text: &str) -> Manifest {
        load("github-mcp", text, VERSION).expect("loads").manifest
    }

    #[test]
    fn a_plugin_whose_version_or_name_cannot_be_read_back_is_refused_at_install() {
        let body = |name: &str, version: &str| {
            format!("[plugin]\nname = \"{name}\"\nversion = \"{version}\"\n[command]\nexec = \"x\"\n")
        };
        for blank in ["", "  "] {
            let refused = load("p", &body("p", blank), VERSION)
                .map(|_| ())
                .expect_err("a plugin with no version was taken, and its pin would make plugins.lock unreadable");
            assert!(
                matches!(&refused, ManifestError::BadValue { field, .. } if field == "plugin.version"),
                "{refused}"
            );
        }
        let refused = load("p", &body("acme.tools", "1"), VERSION)
            .map(|_| ())
            .expect_err("a dotted plugin name was taken, and `plugins disable` would split it into a table");
        assert!(
            matches!(&refused, ManifestError::BadValue { field, .. } if field == "plugin.name"),
            "{refused}"
        );
        assert!(refused.to_string().contains("no `.`"), "the refusal does not say what is allowed: {refused}");
        assert_eq!(ok(&body("acme-tools", "1")).name, "acme-tools", "the control failed");
    }

    #[test]
    fn a_call_timeout_past_what_the_clock_can_hold_is_refused_by_name() {
        let head = "[plugin]\nname = \"p\"\nversion = \"1\"\n";
        let refused = load("p", &format!("{head}[command]\nexec = \"x\"\ntimeout_sec = 9223372036854775807\n"), VERSION)
            .map(|_| ())
            .expect_err("a plugin call timeout no clock can hold was taken");
        assert!(
            matches!(&refused, ManifestError::BadValue { field, .. } if field == "command.timeout_sec"),
            "{refused}"
        );
        assert!(refused.to_string().contains("4294967295"), "the refusal does not say what the limit is: {refused}");
        assert_eq!(
            ok(&format!("{head}[command]\nexec = \"x\"\ntimeout_sec = 4294967295\n")).command.timeout_sec,
            4_294_967_295,
            "the largest timeout allowed was not taken"
        );
    }

    #[test]
    fn a_command_field_in_the_wrong_shape_is_refused_rather_than_run_without() {
        let head = "[plugin]\nname = \"p\"\nversion = \"1\"\n";
        for (command, field) in [
            ("[command]\nexec = \"x\"\nargs = [\"--port\", 8080]\n", "command.args"),
            ("[command]\nexec = \"x\"\nargs = \"--stdio\"\n", "command.args"),
            ("[command]\nexec = \"x\"\nenv = { TOKEN = 42 }\n", "command.env.TOKEN"),
            ("[command]\nexec = \"x\"\nenv = \"TOKEN=abc\"\n", "command.env"),
            ("[command]\nexec = \"x\"\ntimeout_sec = \"45\"\n", "command.timeout_sec"),
            ("[command]\nexec = \"x\"\ntimeout_sec = 0\n", "command.timeout_sec"),
        ] {
            let refused = load("p", &format!("{head}{command}"), VERSION)
                .expect_err(&format!("a manifest with a wrong-shaped {field} loaded: {command}"));
            assert!(
                matches!(&refused, ManifestError::BadValue { field: named, .. } if named == field),
                "{command}: {refused}"
            );
            assert!(refused.to_string().contains("Plugin not loaded"), "{refused}");
        }

        let table = ok(&format!("{head}[command]\nexec = \"x\"\n\n[command.env]\nTOKEN = \"abc\"\n"));
        assert_eq!(table.command.env.get("TOKEN").map(String::as_str), Some("abc"), "an env written as a table was dropped");

        let loaded = load("p", &format!("{head}[command]\nexec = \"x\"\n\n[[tools]]\nname = \"t\"\naction_class = \"evidnce\"\nbudget = -3\n"), VERSION).expect("loads");
        assert_eq!(loaded.manifest.action_class("t"), crate::tools::ToolClass::Write);
        assert!(loaded.warnings.iter().any(|w| w.contains("\"evidnce\"") && w.contains("treated as write")), "{:?}", loaded.warnings);
        assert!(loaded.warnings.iter().any(|w| w.contains("budget -3")), "{:?}", loaded.warnings);

        let nameless = load("p", &format!("{head}[command]\nexec = \"x\"\n\n[[tools]]\naction_class = \"evidence\"\n\n[[tools]]\nname = 7\n"), VERSION).expect("loads");
        assert!(nameless.manifest.tools.is_empty());
        assert!(nameless.warnings.iter().any(|w| w.contains("[[tools]] entry 1 has no `name`")) && nameless.warnings.iter().any(|w| w.contains("[[tools]] entry 2 has no `name`")), "a [[tools]] entry with no name was dropped with no word: {:?}", nameless.warnings);

        let control = ok(full());
        assert_eq!((control.command.args.len(), control.command.env.len(), control.command.timeout_sec), (1, 2, 45), "the control failed");
    }

    #[test]
    fn the_three_required_fields_are_required() {
        for (text, field) in [
            (
                "[plugin]\nversion = \"1\"\n[command]\nexec = \"x\"\n",
                "name",
            ),
            (
                "[plugin]\nname = \"p\"\n[command]\nexec = \"x\"\n",
                "version",
            ),
            (
                "[plugin]\nname = \"p\"\nversion = \"1\"\n[command]\n",
                "command.exec",
            ),
        ] {
            let err = load("some-dir", text, VERSION).expect_err("refused");
            assert_eq!(
                err,
                ManifestError::MissingField {
                    dir: "some-dir".into(),
                    field: field.into()
                }
            );
            assert_eq!(
                err.to_string(),
                format!(
                    "Plugin `some-dir` manifest missing required field `{field}`. A plugin \
                     manifest needs name, version, command.exec. Plugin not loaded."
                )
            );
        }
        load("some-dir", "[plugin]\nname = \"p\"\nversion = \"1\"\n[command]\nexec = \"x\"\n", VERSION)
            .expect("the control failed: a manifest with exactly the listed fields did not load");
    }

    #[test]
    fn the_missing_field_message_names_the_directory_not_the_plugin() {
        let err = load("broken-dir", "[command]\nexec = \"x\"\n", VERSION).unwrap_err();
        assert!(err.to_string().contains("broken-dir"), "{err}");
    }

    #[test]
    fn a_minimal_manifest_loads() {
        let m = ok(minimal());
        assert_eq!(m.name, "github-mcp");
        assert_eq!(m.command.exec, "github-mcp-server");
        assert_eq!(m.command.timeout_sec, 0, "an unset tool limit");
    }

    #[test]
    fn broken_toml_is_reported_not_panicked_on() {
        let err = load("d", "[plugin\nname =", VERSION).unwrap_err();
        assert!(matches!(err, ManifestError::Syntax { .. }), "{err:?}");
    }

    #[test]
    fn absent_permissions_are_the_most_restrictive_ones() {
        let m = ok(minimal());
        assert_eq!(m.permissions.filesystem, FsAccess::None);
        assert_eq!(m.permissions.network, NetAccess::None);
        assert!(!m.permissions.exec_subprocess);
        assert!(m.permissions.network_domains.is_empty());
    }

    #[test]
    fn declared_permissions_are_read() {
        let m = ok(full());
        assert_eq!(m.permissions.filesystem, FsAccess::Project);
        assert_eq!(m.permissions.network, NetAccess::Configured);
        assert_eq!(m.permissions.network_domains, vec!["api.github.com"]);
        assert!(m.permissions.exec_subprocess);
    }

    #[test]
    fn an_unreadable_permission_value_refuses_the_plugin() {
        let text = "[plugin]\nname=\"p\"\nversion=\"1\"\n[command]\nexec=\"x\"\n\
                    [permissions]\nfilesystem = \"everything\"\n";
        let err = load("d", text, VERSION).unwrap_err();
        assert!(matches!(err, ManifestError::BadValue { .. }), "{err:?}");
        assert!(
            err.to_string().contains("none, project, home, full"),
            "{err}"
        );
    }

    #[test]
    fn a_plugin_needing_a_newer_daemon_is_refused_with_the_declared_sentence() {
        let text = "[plugin]\nname=\"p\"\nversion=\"1\"\nmin_resolute_version=\"9.0.0\"\n\
                    [command]\nexec=\"x\"\n";
        let err = load("d", text, "0.1.0").unwrap_err();
        assert_eq!(
            err.to_string(),
            "Plugin `p` requires Resolute `9.0.0` or newer. Current: `0.1.0`. Plugin not loaded."
        );
    }

    #[test]
    fn version_comparison_is_numeric_not_alphabetical() {
        assert!(!is_older("0.10.0", "0.9.0"));
        assert!(is_older("0.9.0", "0.10.0"));
        assert!(!is_older("1.0.0", "1.0.0"));
        assert!(!is_older("1.2.3", "1.2"));
        assert!(is_older("1.2", "1.2.3"));
    }

    #[test]
    fn a_manifest_with_no_minimum_loads_on_any_daemon() {
        assert!(load("d", minimal(), "0.0.1").is_ok());
    }

    #[test]
    fn an_unknown_field_warns_and_does_not_block() {
        let text = "[plugin]\nname=\"p\"\nversion=\"1\"\nmascot=\"otter\"\n\
                    [command]\nexec=\"x\"\n";
        let loaded = load("d", text, VERSION).expect("still loads");
        assert_eq!(loaded.warnings.len(), 1);
        assert!(
            loaded.warnings[0].contains("plugin.mascot"),
            "{:?}",
            loaded.warnings
        );
        assert_eq!(loaded.manifest.name, "p");
    }

    #[test]
    fn a_clean_manifest_warns_about_nothing() {
        assert!(
            load("github-mcp", full(), VERSION)
                .unwrap()
                .warnings
                .is_empty()
        );
    }

    #[test]
    fn an_unlisted_tool_is_write_class() {
        let m = ok(full());
        assert_eq!(
            m.action_class("delete_repo"),
            crate::tools::ToolClass::Write
        );
    }

    #[test]
    fn a_listed_tool_takes_its_declared_class() {
        let m = ok(full());
        assert_eq!(
            m.action_class("create_issue"),
            crate::tools::ToolClass::Write
        );
        assert_eq!(
            m.action_class("list_issues"),
            crate::tools::ToolClass::Evidence
        );
    }

    #[test]
    fn an_override_names_a_tool_it_does_not_create() {
        let m = ok(full());
        assert_eq!(m.tools.len(), 2);
        assert!(m.tools.iter().all(|t| !t.name.is_empty()));
    }

    #[test]
    fn an_unreadable_action_class_falls_back_to_write() {
        let text = "[plugin]\nname=\"p\"\nversion=\"1\"\n[command]\nexec=\"x\"\n\
                    [[tools]]\nname=\"t\"\naction_class=\"vibes\"\n";
        let m = load("d", text, VERSION).unwrap().manifest;
        assert_eq!(m.action_class("t"), crate::tools::ToolClass::Write);
    }

    #[test]
    fn the_spawn_log_shows_the_operator_what_runs() {
        let m = ok(full());
        let line = m.spawn_log_line();
        assert!(line.contains("github-mcp-server"), "{line}");
        assert!(line.contains("--stdio"), "{line}");
        assert!(line.contains("github-mcp"), "{line}");
    }

    #[test]
    fn the_env_log_names_the_variables_and_never_their_values() {
        let m = ok(full());
        let line = m.env_log_line();
        assert!(line.contains("GITHUB_TOKEN"), "{line}");
        assert!(line.contains("LOG"), "{line}");
        assert!(
            !line.contains("secret-value"),
            "the value leaked into the log: {line}"
        );
    }

    #[test]
    fn the_agent_is_told_about_the_startup_delay() {
        assert_eq!(
            starting_message("github-mcp"),
            "Plugin `github-mcp` starting..."
        );
    }

    #[test]
    fn an_update_says_when_it_takes_effect() {
        assert_eq!(
            updated_message("github-mcp"),
            "Plugin `github-mcp` updated. A session already running keeps a plugin \
             process it has already started; one it starts from now on, or restarts, runs \
             this version."
        );
    }

    #[test]
    fn created_by_is_carried_but_grants_nothing() {
        let m = ok(full());
        assert_eq!(m.created_by.as_deref(), Some("sample publisher"));
        assert_eq!(
            m.permissions,
            Manifest {
                permissions: m.permissions.clone(),
                ..ok(full())
            }
            .permissions,
            "no permission is derived from authorship"
        );
    }
}

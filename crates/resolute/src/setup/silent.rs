use std::io;

use crate::config::schema::{self, Field, Ty};
use crate::storage::perms::{Class, Policy};
use crate::storage::{Layout, atomic, tree};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub created_dirs: Vec<std::path::PathBuf>,
    pub wrote_config: bool,
}

impl Outcome {
    pub fn is_first_run(&self) -> bool {
        !self.created_dirs.is_empty() || self.wrote_config
    }
}

#[derive(Debug)]
pub struct SetupError {
    pub path: std::path::PathBuf,
    pub source: io::Error,
}

impl std::fmt::Display for SetupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Cannot create home directory at {}. Check permissions and disk space.\n  ({})",
            self.path.display(),
            self.source
        )
    }
}

impl std::error::Error for SetupError {}

pub fn run(layout: &Layout, policy: Policy) -> Result<Outcome, SetupError> {
    #[cfg(test)]
    { run_checked(layout, policy, &|| {}) }
    #[cfg(not(test))]
    { run_checked(layout, policy) }
}

fn run_checked(layout: &Layout, policy: Policy, #[cfg(test)] before_write: &dyn Fn()) -> Result<Outcome, SetupError> {
    let created_dirs = tree::ensure(layout).map_err(|source| SetupError {
        path: layout.root().to_path_buf(),
        source,
    })?;

    let config_path = layout.config();
    let wrote_config = if config_path.try_exists().map_err(|source| SetupError { path: config_path.clone(), source })? {
        false
    } else {
        let _guard = crate::config::edit::write_lock(&config_path).map_err(|source| SetupError {
            path: config_path.clone(),
            source: io::Error::other(source),
        })?;
        if config_path.try_exists().map_err(|source| SetupError { path: config_path.clone(), source })? {
            false
        } else {
            let body = reference_config();
            atomic::refuse_linked_configuration(&config_path).map_err(|source| SetupError {
                path: config_path.clone(),
                source,
            })?;
            #[cfg(test)]
            before_write();
            atomic::write_replace(&config_path, body.as_bytes(), policy, Class::Private).map_err(
                |source| SetupError {
                    path: config_path.clone(),
                    source,
                },
            )?;
            true
        }
    };

    Ok(Outcome {
        created_dirs,
        wrote_config,
    })
}

pub fn reference_config() -> String {
    let mut out = String::new();
    out.push_str(HEADER);

    for field in schema::ROOT.iter().filter(|f| !is_table(&f.ty)) {
        push_field(&mut out, field, "");
    }

    for field in schema::ROOT.iter().filter(|f| is_table(&f.ty)) {
        out.push('\n');
        match &field.ty {
            Ty::Table(inner) => {
                out.push_str(&format!("# [{}]\n", field.key));
                for sub in inner.iter().filter(|f| !is_table(&f.ty)) {
                    push_field(&mut out, sub, field.key);
                }
                for sub in inner.iter().filter(|f| is_table(&f.ty)) {
                    out.push_str(&format!("# [{}.{}]\n", field.key, sub.key));
                    if let Ty::Table(deep) = &sub.ty {
                        let table = format!("{}.{}", field.key, sub.key);
                        for leaf in deep.iter() {
                            push_field(&mut out, leaf, &table);
                        }
                    }
                }
            }
            Ty::MapOf(_) => {
                out.push_str(&format!(
                    "# [{}]\n#   Operator-chosen keys. See the manual for the shape.\n",
                    field.key
                ));
            }
            _ => {}
        }
    }

    out.push_str(FOOTER);
    out
}

fn is_table(ty: &Ty) -> bool {
    matches!(ty, Ty::Table(_) | Ty::MapOf(_))
}

fn push_field(out: &mut String, field: &Field, table: &str) {
    match (field.default, unset_said(table, field.key)) {
        (Some(value), _) => out.push_str(&format!("# {} = {}\n", field.key, value.written_as())),
        (None, Some(said)) => out.push_str(&format!("# {}: {NO_DEFAULT}; unset, {said}.\n", field.key)),
        (None, None) => out.push_str(&format!("# {}: {NO_DEFAULT}.\n", field.key)),
    }
}

const NO_DEFAULT: &str = "no default";

fn unset_said(table: &str, key: &str) -> Option<&'static str> {
    UNSET.iter().find(|(held, named, _)| *held == table && *named == key).map(|(_, _, said)| *said)
}

const UNSET: &[(&str, &str, &str)] = &[
    ("context_management", "pin_budget", "pins use the shared pin_share size budget without an additional count cap"),
    ("", "max_turns", "a session has no turn limit, as with 0"),
    ("", "model_timeout_sec", "a model attempt keeps waiting, with a notice after 60 seconds"),
    ("", "model_max_retries", "each model's own retry count is used, 3 when its manifest declares none; a value here is a ceiling over every model"),
    ("", "allowed_tools", "no tool is restricted by it; an empty list permits no tools"),
    ("", "disallowed_tools", "no tool is refused by name"),
    ("", "secrets_file", "secrets are read from secrets.toml beside this file"),
    ("", "data_root", "the data root is RESOLUTE_HOME, or .resolute in your home folder; this key is read from the system layer only"),
    ("", "mcp_relay", "no relay rules"),
    ("", "max_tool_calls_per_turn", "the tool calls in a turn are not capped; 0 here allows none"),
    ("", "starting_model", "a session starts on the model [model] describes"),
    ("", "grants", "no standing grants"),
    ("hooks", "working_directory", "hooks run from / rather than the session project"),
    ("bash_allowlist", "commands", "the built-in read and test commands; a list here adds prefixes to them"),
    ("memory", "topic_char_limit", "a topic's rendered size is not limited"),
    ("agent_runtime", "answers_messages", "the install's own agent answers every chat; with agent_runtime.multi_agent on, a chat bot no installed agent names is not connected"),
    ("platforms", "allowed_chat_ids", "no bot connects"),
    ("platforms", "chat_daily_cost_limit", "chat the install's own agent answers has no daily spending cap"),
    ("platforms", "chat_monthly_cost_limit", "chat the install's own agent answers has no monthly spending cap"),
    ("platforms", "allowed_user_ids", "groups permit nobody; an explicitly allowed private conversation permits its own peer"),
    ("platforms.telegram", "token", "the Telegram bot does not connect"),
    ("platforms.telegram", "webhook_url", "webhook mode does not start; it needs one"),
    ("platforms.telegram", "webhook_port", "webhook mode does not start; it needs one"),
    ("platforms.telegram", "webhook_secret", "a generated secret the daemon keeps is used"),
    ("platforms.telegram", "webhook_allowed_ips", "the built-in Telegram and loopback ranges apply; an empty list admits no deliveries"),
    ("platforms.telegram", "webhook_trusted_proxies", "no proxy is trusted"),
    ("platforms.discord", "token", "the Discord bot does not connect"),
    ("platforms.slack", "token", "the Slack bot does not connect; it needs both Slack credentials"),
    ("platforms.slack", "app_token", "the Slack bot does not connect; it needs both Slack credentials"),
    ("schedule", "reminder_destination", "a reminder for an external platform is not sent there; the daemon logs it and keeps it on the dashboard"),
    ("limits", "question_timeout_minutes", "a question waits until it is answered"),
    ("limits", "container_build_timeout_secs", "a container build goes on past 900 seconds with a notice and a job handle"),
    ("limits", "container_action_timeout_secs", "a container action goes on past 120 seconds with a notice and a job handle"),
    ("limits", "migration_timeout_secs", "a migration script goes on past 600 seconds with a notice"),
    ("limits", "tool_wall_time_max_secs", "a tool call goes on past 600 seconds with a notice and a job handle"),
    ("network", "egress_allowlist", "Absent: public internet open for web tools and the command bridge; an explicitly written [] closes every destination"),
    ("plugins", "sources", "a bare plugin name is looked for in the working directory only"),
    ("web", "timeout_secs", "a request goes on past 30 seconds with a notice, and ends when the peer stops sending for 120 seconds"),
    ("web", "user_agent", "resolute/ and the installed version is sent"),
    ("web.search", "base_url", "the provider's built-in endpoint is used; SearXNG needs one"),
    ("web.search", "api_key", "no key is sent; the hosted providers need one"),
    ("dashboard", "served_as", "only the bound address and loopback names are admitted as the Host"),
    ("dashboard", "port", "port 1776 is tried, then up to 1800, then one the kernel picks; 0 asks the kernel at once"),
    ("scan", "analyzers", "the analyzers are detected from the project"),
    ("display", "chat_font", "the dashboard uses Arial and its fallbacks"),
    ("display", "chat_size", "the dashboard uses 16 pixels"),
    ("display", "theme", "the dashboard follows the browser's light or dark preference"),
    ("display", "color", "the dashboard uses blue"),
    ("operator", "name", "the agent is not told your name"),
    ("operator", "agent_name", "the agent has no name of its own"),
    ("operator", "email", "the agent is not told you have an address"),
    ("operator", "time_zone", "this machine's own time zone is used, and the agent is told you have not chosen one"),
    ("update", "mode", "the daemon checks for no updates, and setup asks"),
    ("backup", "folder", "resolute backup now, list and restore refuse until one is set"),
    ("mcp_server", "certificate_file", "no TLS certificate is configured; the network door needs encryption or deliberate plain consent"),
    ("mcp_server", "identity_file", "no TLS identity is configured; an encrypted listener needs a matching private DER key"),
    ("mcp_server", "trusted_interfaces", "no VPN interface is trusted; only home interfaces are used"),
    ("mcp_server", "trusted_ranges", "no remote routed ranges are trusted; only connected trusted subnets are used"),
    ("mcp_server", "unix_socket", "mcp.sock under the data root"),
    ("mcp_server", "allowed_origins", "a request carrying an Origin header is refused"),
    ("mcp_server", "exposed_roots", "no directory is offered as a root"),
    ("mcp_server", "call_timeout_secs", "a call goes on past 300 seconds with a notice to the client"),
    ("model", "backend", "this section names no provider"),
    ("model", "id", "this section names no model, and a connection without one is refused"),
    ("model", "license_class", "the class comes from the model registry, or from the provider"),
    ("model", "api_key", "no credential is sent; whether one is needed depends on the endpoint"),
    ("model", "base_url", "the provider catalog endpoint is used; a provider without one needs it"),
    ("model", "context_length", "an installed manifest's window is used, or the window is unknown"),
    ("model", "temperature", "no temperature is sent unless a chosen mode supplies one"),
    ("model", "max_tokens", "the installed manifest's limit is sent, if it declares one"),
    ("model", "top_p", "the installed manifest's value is sent, if it declares one"),
    ("model", "reasoning_effort", "a chosen mode's effort is used, or none is asked for"),
    ("redaction", "allow", "nothing is exempted from redaction"),
    ("stores", "prompts", "prompts under the data root"),
    ("stores", "notes", "notes under the data root"),
    ("stores", "automations", "automations under the data root"),
    ("stores", "schedule", "schedule under the data root"),
    ("stores", "automation_results", "results under the automations directory"),
    ("stores", "projects", "~/Projects"),
];

const HEADER: &str = "\
# Resolute configuration - user layer.
#
# Every line here is commented out, and that is deliberate: Resolute runs on its
# built-in defaults and forces nothing. This file is a reference. Uncomment a
# line to change a value, leave it alone to keep the default.
#
# The values shown ARE the built-in defaults. `resolute config defaults` prints
# the same set, and `resolute config show` prints what is actually in effect
# along with which file and line each value came from.
#
# Three layers merge, later winning over earlier: system, then this file, then
# a project's .resolute/config.toml. A project's layer arrives with the
# repository rather than from you, so the keys that decide which programs run on
# your machine, what they may reach, and whether they are confined at all are
# read from the system layer and this one only; you are told on your first
# screen when a project sets one.
#
# Secrets never belong in this file. Use an environment variable reference
# (\"${OPENROUTER_API_KEY}\") or the secrets file. See the manual.

";

const FOOTER: &str = "\n\
# A line that reads `name: no default` is a key with no built-in default. It
# says what leaving the key unset does; write `name = value` to set it.
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_a_first_run_writes_says_which_layer_decides_what_runs() {
        let root = temp("header");
        let layout = crate::storage::Layout::at(&root);
        run(&layout, crate::storage::perms::Policy::default()).expect("a first run writes");
        let held = std::fs::read_to_string(layout.config()).expect("the config was written");
        assert!(
            held.contains(HEADER),
            "the file a first run writes does not carry the header this walk reads, \
             so every assertion below is about a constant rather than about the \
             file:\n{held}"
        );

        let flowed: String = held
            .lines()
            .map(|line| line.trim_start_matches('#').trim())
            .collect::<Vec<&str>>()
            .join(" ");
        assert!(
            flowed.contains("repository rather than from you"),
            "the file describes three layers merging without saying that a \
             project's is not the operator's, so a fresh operator reads that a \
             checkout can set anything:\n{flowed}"
        );
        assert!(
            flowed.contains("system, then this file, then a project's"),
            "the header no longer states the order the layers merge in:\n{flowed}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-silent-{}-{:?}-{name}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        root
    }


    #[test]
    fn a_config_change_interleaved_with_first_setup_is_not_overwritten() {
        let root = temp("first-write-interleave");
        let layout = Layout::at(&root);
        let worker = std::sync::Mutex::new(None);
        let (sent, done) = std::sync::mpsc::channel();
        run_checked(&layout, Policy::default(), &|| {
            let probe = crate::storage::lock::exclusive_within(&layout.config(), std::time::Duration::ZERO);
            let can_finish = probe.was_taken();
            drop(probe);
            let path = layout.config();
            let sent = sent.clone();
            *worker.lock().unwrap() = Some(std::thread::spawn(move || {
                crate::config::edit::set(&path, "display.theme", crate::config::edit::Setting::Str("light".to_string())).unwrap();
                sent.send(()).unwrap();
            }));
            if can_finish {
                done.recv_timeout(std::time::Duration::from_secs(10)).expect("the unheld configuration writer finishes before the initial replace");
            }
        }).unwrap();
        worker.into_inner().unwrap().unwrap().join().unwrap();
        let held = std::fs::read_to_string(layout.config()).unwrap().parse::<toml_edit::DocumentMut>().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(held.get("display").and_then(|table| table.get("theme")).and_then(toml_edit::Item::as_str), Some("light"), "first setup replaced the operator's completed configuration change");
    }

    #[test]
    fn first_run_creates_the_tree_and_the_config() {
        let root = temp("first-run");
        let layout = Layout::at(&root);

        let outcome = run(&layout, Policy::default()).unwrap();

        assert!(outcome.is_first_run());
        assert!(outcome.wrote_config);
        assert!(!outcome.created_dirs.is_empty());
        assert!(layout.config().exists());
        for dir in tree::directories(&layout) {
            assert!(dir.is_dir(), "{} should exist", dir.display());
        }
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_second_run_changes_nothing() {
        let root = temp("idempotent");
        let layout = Layout::at(&root);

        run(&layout, Policy::default()).unwrap();
        let before = std::fs::read_to_string(layout.config()).unwrap();

        let second = run(&layout, Policy::default()).unwrap();

        assert!(!second.is_first_run());
        assert!(!second.wrote_config);
        assert!(second.created_dirs.is_empty());
        assert_eq!(std::fs::read_to_string(layout.config()).unwrap(), before);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn an_existing_config_is_never_overwritten() {
        let root = temp("no-clobber");
        let layout = Layout::at(&root);
        tree::ensure(&layout).unwrap();
        std::fs::write(layout.config(), "default_mode = \"delta\"\n").unwrap();

        let outcome = run(&layout, Policy::default()).unwrap();

        assert!(!outcome.wrote_config);
        assert_eq!(
            std::fs::read_to_string(layout.config()).unwrap(),
            "default_mode = \"delta\"\n"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn an_unwritable_root_reports_the_declared_sentence() {
        let root = temp("unwritable");
        std::fs::create_dir_all(&root).unwrap();
        let blocked = root.join("blocked");
        std::fs::create_dir_all(&blocked).unwrap();

        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&blocked).unwrap().permissions();
        perms.set_mode(0o500);
        std::fs::set_permissions(&blocked, perms).unwrap();

        let layout = Layout::at(blocked.join("home"));
        let err = run(&layout, Policy::default()).expect_err("should fail");
        let message = err.to_string();
        assert!(
            message.contains("Cannot create home directory at"),
            "{message}"
        );
        assert!(
            message.contains("Check permissions and disk space."),
            "{message}"
        );

        let mut perms = std::fs::metadata(&blocked).unwrap().permissions();
        perms.set_mode(0o700);
        std::fs::set_permissions(&blocked, perms).unwrap();
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_generated_config_is_entirely_commented_out() {
        let body = reference_config();
        for (n, line) in body.lines().enumerate() {
            let trimmed = line.trim();
            assert!(
                trimmed.is_empty() || trimmed.starts_with('#'),
                "line {} is live config: {line:?}",
                n + 1
            );
        }
    }

    #[test]
    fn the_generated_config_parses_as_empty_toml() {
        let body = reference_config();
        let parsed: toml_edit::DocumentMut = body.parse().expect("should parse");
        assert!(
            parsed.as_table().is_empty(),
            "the reference config must contribute no keys"
        );
    }

    #[test]
    fn every_top_level_schema_key_appears() {
        let body = reference_config();
        for field in schema::ROOT {
            let shown = body.contains(&format!("# {} = ", field.key))
                || body.contains(&format!("# {}: {NO_DEFAULT}", field.key))
                || body.contains(&format!("# [{}]", field.key));
            assert!(shown, "{} is missing from the reference config", field.key);
        }
    }

    #[test]
    fn nested_table_keys_appear_under_their_header() {
        let body = reference_config();
        assert!(body.contains("# [daemon]"));
        assert!(body.contains("# socket_path = "));
        assert!(body.contains("# [daemon_log]"));
    }

    #[test]
    fn top_level_keys_are_emitted_before_any_table_header() {
        let body = reference_config();
        let first_header = body.find("# [").expect("there should be a table header");
        let max_turns = body
            .find("# max_turns: ")
            .expect("max_turns should be shown");
        assert!(
            max_turns < first_header,
            "top-level keys must precede every table header"
        );
    }

    #[test]
    fn defaults_shown_match_the_schema_defaults() {
        let body = reference_config();
        assert!(body.contains("# default_mode = \"none\""));
        assert!(body.contains("# plan_approval = false"));
        assert!(body.contains("# max_turns: no default; unset, "));
    }

    #[test]
    fn every_key_the_generated_config_offers_is_one_the_schema_declares() {
        let body = reference_config();
        let mut table = String::new();
        let mut undeclared: Vec<String> = Vec::new();
        for line in body.lines() {
            let line = line.trim();
            if let Some(header) = line.strip_prefix("# [").and_then(|t| t.strip_suffix("]")) {
                table = header.to_string();
                continue;
            }
            let Some(rest) = line.strip_prefix("# ") else {
                continue;
            };
            let Some((name, _)) = rest.split_once(" = ") else {
                continue;
            };
            if name.contains(' ') || name.is_empty() {
                continue;
            }
            let dotted = match table.is_empty() {
                true => name.to_string(),
                false => format!("{table}.{name}"),
            };
            if !crate::config::schema::is_declared(&dotted) {
                undeclared.push(dotted);
            }
        }
        assert!(
            undeclared.is_empty(),
            "the generated configuration offers keys the schema does not declare, so an \
             operator who uncomments one edits a line the loader drops: {undeclared:?}"
        );
    }

    fn loaded(text: &str) -> (crate::config::value::Table, Vec<String>) {
        let mut diags = crate::config::diag::Diagnostics::new();
        let parsed = crate::config::load::parse_str(crate::config::value::Layer::User, std::path::Path::new("config.toml"), text, &mut diags)
            .map(|parsed| parsed.table)
            .unwrap_or_default();
        let mut table = crate::config::value::Table::new();
        crate::config::merge::merge_table(&mut table, parsed, "", &mut diags);
        crate::config::validate::validate(&mut table, schema::ROOT, &mut diags);
        (table, diags.items().iter().map(|said| format!("{said:?}")).collect())
    }

    fn leaves(fields: &[Field], table: &str, out: &mut Vec<(String, bool)>) {
        for field in fields {
            let path = match table {
                "" => field.key.to_string(),
                _ => format!("{table}.{}", field.key),
            };
            match &field.ty {
                Ty::Table(inner) => leaves(inner, &path, out),
                Ty::MapOf(_) => {}
                _ => out.push((path, field.default.is_some())),
            }
        }
    }

    #[test]
    fn a_line_uncommented_as_written_loads_and_means_what_it_says() {
        let body = reference_config();
        let (unset, unset_said) = loaded("");
        assert!(unset_said.is_empty(), "the control failed: an empty configuration did not load cleanly: {unset_said:?}");
        let mut table = String::new();
        let mut shown_as_a_value: Vec<String> = Vec::new();
        let mut shown_as_unset: Vec<String> = Vec::new();
        let mut wrong: Vec<String> = Vec::new();
        for line in body.lines() {
            if let Some(header) = line.strip_prefix("# [").and_then(|rest| rest.strip_suffix(']')) {
                table = header.to_string();
                continue;
            }
            let Some(rest) = line.strip_prefix("# ") else { continue };
            let path = |name: &str| match table.is_empty() {
                true => name.to_string(),
                false => format!("{table}.{name}"),
            };
            if let Some((name, said)) = rest.split_once(": no default; unset, ")
                && !name.contains(' ')
            {
                assert!(said.ends_with('.') && said.len() > 2, "{} says nothing about leaving it unset: {line}", path(name));
                shown_as_unset.push(path(name));
                continue;
            }
            let Some((name, _)) = rest.split_once(" = ") else { continue };
            if name.contains(' ') || name.is_empty() {
                continue;
            }
            let dotted = path(name);
            shown_as_a_value.push(dotted.clone());
            let text = match table.is_empty() {
                true => format!("{rest}\n"),
                false => format!("[{table}]\n{rest}\n"),
            };
            let (with, said) = loaded(&text);
            if !said.is_empty() {
                wrong.push(format!("`{line}` uncommented is refused or warned about: {said:?}"));
                continue;
            }
            let before = crate::config::value::get(&unset, &dotted).map(|entry| entry.node.clone());
            let after = crate::config::value::get(&with, &dotted).map(|entry| entry.node.clone());
            if before != after {
                wrong.push(format!("`{line}` uncommented changes {dotted} from {before:?}, what an unset key means, to {after:?}"));
            }
        }
        let mut every = Vec::new();
        leaves(schema::ROOT, "", &mut every);
        for (path, has_a_default) in &every {
            match (*has_a_default, shown_as_a_value.contains(path), shown_as_unset.contains(path)) {
                (true, true, false) | (false, false, true) => {}
                (true, _, _) => wrong.push(format!("{path} has a default and is not shown as `name = default`")),
                (false, _, _) => wrong.push(format!("{path} has no default and is not shown as `name: no default; unset, ...`")),
            }
        }
        assert!(shown_as_a_value.len() > 50, "the control failed: only {} value lines were read from the generated file", shown_as_a_value.len());
        assert!(wrong.is_empty(), "the generated configuration says something its lines do not do:\n  {}", wrong.join("\n  "));
    }

    #[test]
    fn there_is_no_default_model_key() {
        assert!(!reference_config().contains("default_model"));
    }

    #[test]
    fn the_header_points_at_the_secrets_mechanisms_rather_than_inviting_a_key() {
        let body = reference_config();
        assert!(body.contains("Secrets never belong in this file"));
    }

    #[test]
    fn the_written_config_is_shareable_until_it_holds_a_credential() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp("perms");
        let layout = Layout::at(&root);
        run(&layout, Policy::default()).unwrap();

        let mode = std::fs::metadata(layout.config())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(
            mode & 0o777,
            0o600,
            "the configuration the walkthrough writes is one an operator may later type a \
             credential into, so it starts closed"
        );
        assert_eq!(
            crate::storage::perms::class_for_a_configuration(&layout.config()),
            crate::storage::perms::Class::Private
        );
        std::fs::write(layout.config(), "[model]\napi_key = \"held here\"\n").unwrap();
        assert_eq!(
            crate::storage::perms::class_for_a_configuration(&layout.config()),
            crate::storage::perms::Class::Private,
            "configuration authority is not treated as private"
        );
        std::fs::remove_dir_all(&root).ok();
    }
}

#[cfg(test)]
mod linked_configuration_rows {
    #[test]
    fn silent_setup_preserves_a_dangling_configuration_link() {
        let root = crate::storage::scratch::root().join(format!("silent-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        let target = root.join("missing-operator-target");
        std::os::unix::fs::symlink(&target, layout.config()).unwrap();
        let result = super::run(&layout, crate::storage::perms::Policy::default());
        let link = std::fs::read_link(layout.config());
        std::fs::write(&target, "model = \"operators-model\"\n").unwrap();
        let existing = super::run(&layout, crate::storage::perms::Policy::default());
        let untouched = std::fs::read_to_string(&target).unwrap();
        let existing_link = std::fs::read_link(layout.config());
        std::fs::remove_dir_all(&root).unwrap();
        let why = result.expect_err("silent setup replaced the dangling link").to_string();
        assert!(why.contains("operator must edit its target directly"), "{why}");
        assert_eq!(link.unwrap(), target);
        assert!(!existing.unwrap().wrote_config, "silent setup tried writing an existing configuration");
        assert_eq!(existing_link.unwrap(), target);
        assert_eq!(untouched, "model = \"operators-model\"\n");
    }
}

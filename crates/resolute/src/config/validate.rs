use super::diag::Diagnostics;
use super::merge::join;
use super::schema::{DefaultVal, Field, Ty, lookup, suggest};
use super::value::{Entry, Node, Origin, Scalar, Table};

pub fn validate(table: &mut Table, fields: &'static [Field], diags: &mut Diagnostics) {
    if let Some(entry) = table.remove(super::RETIRED_MAIL_TABLE) {
        let file = entry.origin.file.as_ref().map(|path| path.display().to_string()).unwrap_or_else(|| "the configuration file".to_string());
        let directory = entry.origin.file.as_ref().and_then(|path| path.parent()).unwrap_or_else(|| std::path::Path::new("."));
        let secrets = super::load::secrets_path(directory, table.get("secrets_file").and_then(|entry| entry.node.as_str()));
        let quoted = format!("'{}'", file.replace('\'', "'\\''"));
        diags.fatal(format!("`[agent_email]` is not supported. Nothing in it is read; its passwords are not used but remain stored. Remove the table with `resolute --config {quoted} config unset agent_email`; remove `agent_email_*` entries from {} too. Then run `resolute config check`.", secrets.display()));
    }
    let (retired_table, retired_key) = crate::mcp::limits::RETIRED_TOOLS_PER_SERVER_KEY.split_once('.').unwrap_or_default();
    if table.get_mut(retired_table).and_then(|entry| entry.node.as_table_mut()).and_then(|fields| fields.remove(retired_key)).is_some() {
        diags.warn(crate::mcp::limits::retired_tools_per_server_note());
    }
    if table.get("model").and_then(|entry| entry.node.as_table()).is_some_and(|fields| fields.contains_key("model_timeout_sec")) {
        diags.fatal("Set `model_timeout_sec` at the root of the configuration, outside [model], then run `resolute config check`.".to_string());
    }
    validate_table(table, fields, "", diags);
    apply_defaults(table, fields);
    a_session_fits_its_memory_budget(table, diags);
    a_reminder_sent_off_this_machine_has_somewhere_to_go(table, diags);
    a_standing_permission_can_match_something(table, diags);
    data_files_are_made_with_the_mode_asked_for(table, diags);
    crate::security::egress::refuse_unreadable_entries(table, diags);
}

fn data_files_are_made_with_the_mode_asked_for(table: &Table, diags: &mut Diagnostics) {
    let Some(raw) = super::value::get(table, "file_permissions").and_then(|entry| entry.node.as_str()) else {
        return;
    };
    if let Err(why) = crate::storage::perms::Policy::from_config(Some(raw)) {
        diags.warn(format!("{why} Data files are made with 0600: Resolute is using 0600 until it is changed."));
    }
}

fn a_session_fits_its_memory_budget(table: &Table, diags: &mut Diagnostics) {
    let integer = |key: &str| super::value::get(table, key).and_then(|entry| entry.node.as_integer());
    if let (Some(session), Some(total)) = (integer("daemon.session_memory_budget_mb"), integer("daemon.total_memory_budget_mb"))
        && session > total
    {
        let origin = super::value::get(table, "daemon.session_memory_budget_mb").map(|entry| entry.origin.layer);
        let default = if origin == Some(super::value::Layer::Default) { " (the default)" } else { "" };
        diags.fatal(format!("`daemon.session_memory_budget_mb = {session}`{default} cannot fit the total memory budget; its largest allowed value is {total}, the value of `daemon.total_memory_budget_mb`. Set `daemon.session_memory_budget_mb` at or below {total}, or raise the total before restarting."));
    }
}

pub const REMINDER_DELIVERY: &str = "schedule.reminder_delivery";

pub(super) fn validate_loaded(table: &Table, root: &std::path::Path, diags: &mut Diagnostics) {
    refuse_unknown_choices(table, diags);
    if let Some(slots) = super::value::get(table, "mcp_server.slots").and_then(|entry| entry.node.as_integer())
        && ![32, 40, 48, 56, 64].contains(&slots) { diags.fatal(format!("MCP places must be 32, 40, 48, 56 or 64. {}", crate::mcp::admission::MANUAL)); }
    if let Some(ranges) = super::value::get(table, "mcp_server.trusted_ranges").and_then(|entry| entry.node.as_array()) {
        for raw in ranges.iter().filter_map(|entry| entry.as_str()) { if let Err(why) = crate::mcp::network::range(raw) { diags.fatal(why); } }
    }
    for key in ["daemon.socket_path", "daemon.pid_path", "daemon.log_path"] {
        let Some(entry) = super::value::get(table, key) else {
            continue;
        };
        if entry.origin.layer == super::value::Layer::Default {
            continue;
        }
        let Some(raw) = entry.node.as_str() else { continue };
        if raw.trim().is_empty() {
            continue;
        }
        let path = root.join(raw);
        if let Err(why) = crate::daemon::pidfile::check_path(&path, key) {
            diags.fatal(why.to_string());
        }
    }
}

fn choice(node: &Node, key: &str, allowed: &[&str], diags: &mut Diagnostics) {
    if !node.as_str().is_some_and(|raw| allowed.contains(&raw)) {
        diags.fatal(format!(
            "`{key} = {}` is not accepted. Change `{key}` to one of the accepted values below.",
            node.render()
        ));
        for chunk in allowed.chunks(8) {
            diags.fatal(format!("Accepted values: {}.", chunk.join(", ")));
        }
    }
}

fn refuse_unknown_choices(table: &Table, diags: &mut Diagnostics) {
    if let Some(raw) = super::value::get(table, "operator.time_zone").and_then(|entry| entry.node.as_str())
        && !raw.trim().is_empty()
        && crate::daemon::settings::named_zone(raw).is_none()
    {
        diags.warn(format!("`operator.time_zone = \"{}\"` is not a named time zone this build knows, so this machine's zone is used. Change it to one such as America/Denver or Europe/London (Settings, General, Time zone), then run `resolute config check`.", raw.chars().filter(|c| !c.is_control()).take(80).collect::<String>()));
    }
    if let Some(entry) = super::value::get(table, "display.code_theme") {
        match entry.node.as_str() {
            Some(name) => {
                if let Some(notice) = crate::cli::ui::markdown::unknown_theme_notice(name) {
                    diags.warn(notice);
                }
            }
            None => choice(&entry.node, "display.code_theme", &crate::cli::ui::markdown::theme_names(), diags),
        }
    }
    if let Some(items) = super::value::get(table, "scan.analyzers").and_then(|e| e.node.as_array()) {
        for (index, item) in items.iter().enumerate() {
            choice(item, &format!("scan.analyzers[{index}]"), &crate::tools::scan::known_analyzers(), diags);
        }
    }
    if let Some(hooks) = super::value::get(table, "hooks.custom").and_then(|e| e.node.as_table()) {
        let positions = crate::hooks::FIRING_POSITIONS;
        for (name, hook) in hooks {
            let Some(fields) = hook.node.as_table() else { continue };
            for (field, values) in [
                ("event", positions),
                ("scope", &["global", "project", "skill", "agent"][..]),
            ] {
                if let Some(entry) = fields.get(field) {
                    choice(&entry.node, &format!("hooks.custom.{name}.{field}"), values, diags);
                }
            }
        }
    }
    if let Some(entry) = super::value::get(table, "model.backend") {
        let yours: Vec<String> = super::value::get(table, "providers")
            .and_then(|providers| providers.node.as_table())
            .map(|providers| providers.keys().cloned().collect())
            .unwrap_or_default();
        let values: Vec<&str> = crate::cli::providers::PROVIDERS
            .iter()
            .map(|p| p.key)
            .chain(yours.iter().map(String::as_str))
            .collect();
        choice(&entry.node, "model.backend", &values, diags);
    }
    if let Some(servers) = super::value::get(table, "mcp.servers").and_then(|e| e.node.as_table()) {
        for (name, server) in servers {
            let Some(fields) = server.node.as_table() else { continue };
            for (field, values) in [
                ("trust_level", &["full", "trusted", "read-only", "ask-each"][..]),
                ("scope", &["global", "session"][..]),
                ("transport", &["stdio", "unix", "sse", "http", "websocket", "ws"][..]),
            ] {
                if let Some(entry) = fields.get(field) {
                    choice(&entry.node, &format!("mcp.servers.{name}.{field}"), values, diags);
                }
            }
        }
    }
    for (key, values) in [
        ("mcp_server.transports", &["stdio", "unix", "sse", "http", "websocket", "ws"][..]),
        ("mcp_server.elicitation_trust_levels", &["operator", "limited", "monitor"][..]),
    ] {
        if let Some(items) = super::value::get(table, key).and_then(|e| e.node.as_array()) {
            for (index, item) in items.iter().enumerate() {
                choice(item, &format!("{key}[{index}]"), values, diags);
            }
        }
    }
}

pub const REMINDER_DESTINATION: &str = "schedule.reminder_destination";

fn a_reminder_sent_off_this_machine_has_somewhere_to_go(table: &Table, diags: &mut Diagnostics) {
    let delivery = super::value::get(table, REMINDER_DELIVERY)
        .and_then(|entry| entry.node.as_str())
        .unwrap_or("dashboard")
        .trim()
        .to_string();
    if delivery.is_empty() || delivery == "dashboard" {
        return;
    }
    let named = super::value::get(table, REMINDER_DESTINATION)
        .and_then(|entry| entry.node.as_str())
        .is_some_and(|held| !held.trim().is_empty());
    if !named {
        diags.warn(format!(
            "`{REMINDER_DELIVERY}` is `{delivery}`, which sends a reminder off this \
             machine, and `{REMINDER_DESTINATION}` names nowhere for it to arrive. \
             Set the channel or chat it goes to, or set `{REMINDER_DELIVERY}` to \
             `dashboard`."
        ));
    }
}

pub const GRANTS_KEY: &str = "grants";

fn a_standing_permission_can_match_something(table: &Table, diags: &mut Diagnostics) {
    let Some(entry) = super::value::get(table, GRANTS_KEY) else {
        return;
    };
    let Node::Array(rows) = &entry.node else {
        return;
    };
    for row in rows {
        let Node::Table(fields) = row else {
            continue;
        };
        let said = |key: &str| fields.get(key).and_then(|held| held.node.as_str());
        let (Some(tool), Some(scope)) = (said("tool"), said("scope")) else {
            continue;
        };
        let Some(parsed) = crate::sandbox::grants::Scope::parse(scope) else {
            continue;
        };
        if tool.starts_with("mcp__") || !crate::tools::call::path_args(tool).is_empty() {
            continue;
        }
        if crate::sandbox::grants::names_no_location(&parsed.glob) {
            continue;
        }
        diags.warn(format!(
            "`[[{GRANTS_KEY}]]` for `{tool}` is scoped to `{scope}`, and a `{tool}` \
             call carries no single path to match that against, so this row admits \
             nothing. Scope it `{}:{}` to stand for every `{tool}` call of that \
             kind, or take it out.",
            parsed.class,
            crate::sandbox::grants::ANY_TARGET
        ));
    }
}

fn holds_a_table(node: &Node) -> bool {
    match node {
        Node::Table(_) => true,
        Node::Array(rows) => rows.iter().any(holds_a_table),
        Node::Scalar(_) => false,
    }
}

fn validate_table(
    table: &mut Table,
    fields: &'static [Field],
    path: &str,
    diags: &mut Diagnostics,
) {
    let mut drop: Vec<String> = Vec::new();

    for (key, entry) in table.iter_mut() {
        let child = join(path, key);
        let Some(field) = lookup(fields, key) else {
            let elsewhere: Vec<String> = super::schema::where_else_it_is_declared(key)
                .into_iter()
                .filter(|held| *held != child)
                .collect();
            let hint = match (suggest(fields, key), elsewhere.as_slice()) {
                (_, [one]) => format!(" That key is read at `{one}`; move it there."),
                (_, [held @ .., last]) => format!(
                    " That key is read at {} or `{last}`; move it under the one you mean.",
                    held.iter()
                        .map(|held| format!("`{held}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                (Some(near), []) => format!(" Did you mean '{near}'?"),
                (None, []) => String::new(),
            };
            let disposal = match holds_a_table(&entry.node) {
                true => "Nothing under it is read.",
                false => "Using the built-in default.",
            };
            diags.warn(format!(
                "Unknown key '{child}' in {}.{hint} {disposal}",
                entry.origin.describe()
            ));
            drop.push(key.clone());
            continue;
        };
        if check(entry, &field.ty, &child, diags) == Disposition::Drop {
            drop.push(key.clone());
        }
    }

    for key in drop {
        table.remove(&key);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Disposition {
    Keep,
    Drop,
}

fn check(entry: &mut Entry, ty: &'static Ty, path: &str, diags: &mut Diagnostics) -> Disposition {
    match ty {
        Ty::Str => {
            expect(entry, "string", path, diags, |n| {
                matches!(n, Node::Scalar(Scalar::String(_)))
            });
        }
        Ty::Bool => {
            expect(entry, "boolean", path, diags, |n| {
                matches!(n, Node::Scalar(Scalar::Boolean(_)))
            });
        }
        Ty::Float => {
            expect(entry, "finite float", path, diags, |n| {
                matches!(n, Node::Scalar(Scalar::Float(held)) if held.is_finite())
            });
        }
        Ty::Int {
            min,
            max,
            unlimited_zero,
            held_count,
        } => {
            if !expect(entry, "integer", path, diags, |n| {
                matches!(n, Node::Scalar(Scalar::Integer(_)))
            }) {
                return Disposition::Keep;
            }
            clamp(entry, *min, *max, *unlimited_zero, *held_count, path, diags);
        }
        Ty::StrArray => {
            let Node::Array(items) = &entry.node else {
                type_error(entry, "array", path, diags);
                return Disposition::Keep;
            };
            if path == "limits.container_cap_add" {
                let allowed = ["CHOWN", "SETUID", "SETGID", "NET_BIND_SERVICE", "DAC_OVERRIDE", "FOWNER"];
                if items.iter().any(|item| !item.as_str().is_some_and(|value| allowed.contains(&value))) {
                    diags.fatal(format!("'{path}' accepts only {}. The operator must choose allowed capabilities in user configuration before restarting.", allowed.join(", ")));
                }
            }
            if let Some(bad) = items.iter().find(|n| n.as_str().is_none()) {
                diags.fatal(format!(
                    "Type error in {} ('{path}'): expects an array of strings, \
                     found {} in the array. Fix the config and restart.",
                    entry.origin.describe(),
                    bad.type_name()
                ));
            }
        }
        Ty::IntArray => {
            let Node::Array(items) = &entry.node else {
                type_error(entry, "array", path, diags);
                return Disposition::Keep;
            };
            if let Some(bad) = items.iter().find(|n| n.as_integer().is_none()) {
                diags.fatal(format!(
                    "Type error in {} ('{path}'): expects an array of integers, \
                     found {} in the array. Fix the config and restart.",
                    entry.origin.describe(),
                    bad.type_name()
                ));
            } else if items.is_empty() {
                diags.fatal(format!(
                    "'{path}' in {} is an empty list; it needs at least one whole number, \
                     and 0 means no wait. Fix the config and restart.",
                    entry.origin.describe()
                ));
            } else if let Some(below) = items.iter().filter_map(|n| n.as_integer()).find(|n| *n < 0) {
                diags.fatal(format!(
                    "'{path}' in {} holds {below}; every value is a whole number of 0 or more. \
                     Fix the config and restart.",
                    entry.origin.describe()
                ));
            } else if let Some(above) = items
                .iter()
                .filter_map(|n| n.as_integer())
                .find(|n| *n as u64 > crate::plugin::supervisor::MAX_BACKOFF_SECONDS)
            {
                diags.fatal(format!(
                    "'{path}' in {} holds {above}; every value is a whole number of seconds \
                     from 0 to {}. Fix the config and restart.",
                    entry.origin.describe(),
                    crate::plugin::supervisor::MAX_BACKOFF_SECONDS
                ));
            }
        }
        Ty::Enum(allowed) => {
            if !expect(entry, "string", path, diags, |n| {
                matches!(n, Node::Scalar(Scalar::String(_)))
            }) {
                return Disposition::Keep;
            }
            let Some(value) = entry.node.as_str() else {
                return Disposition::Keep;
            };
            if !allowed.contains(&value) {
                choice(&entry.node, path, allowed, diags);
                return Disposition::Keep;
            }
        }
        Ty::Table(sub) => {
            let Node::Table(inner) = &mut entry.node else {
                type_error(entry, "table", path, diags);
                return Disposition::Keep;
            };
            validate_table(inner, sub, path, diags);
            apply_defaults(inner, sub);
        }
        Ty::MapOf(value_ty) => {
            let Node::Table(inner) = &mut entry.node else {
                type_error(entry, "table", path, diags);
                return Disposition::Keep;
            };
            let mut drop: Vec<String> = Vec::new();
            for (key, child) in inner.iter_mut() {
                if check(child, value_ty, &join(path, key), diags) == Disposition::Drop {
                    drop.push(key.clone());
                }
            }
            for key in drop {
                inner.remove(&key);
            }
        }
        Ty::Free => {}
    }
    Disposition::Keep
}

fn expect(
    entry: &mut Entry,
    expected: &str,
    path: &str,
    diags: &mut Diagnostics,
    ok: impl Fn(&Node) -> bool,
) -> bool {
    if ok(&entry.node) {
        return true;
    }
    type_error(entry, expected, path, diags);
    false
}

fn type_error(entry: &Entry, expected: &str, path: &str, diags: &mut Diagnostics) {
    diags.fatal(format!(
        "Type error in {} ('{path}'): expects {expected}, got {} {}. \
         Fix the config and restart.",
        entry.origin.describe(),
        entry.node.type_name(),
        entry.node.render()
    ));
}

fn clamp(
    entry: &mut Entry,
    min: Option<i64>,
    max: Option<i64>,
    unlimited_zero: bool,
    held_count: bool,
    path: &str,
    diags: &mut Diagnostics,
) {
    let Node::Scalar(Scalar::Integer(value)) = entry.node else {
        return;
    };

    if unlimited_zero && value == 0 {
        return;
    }

    let clamped = match (min, max) {
        (Some(lo), _) if value < lo => Some(lo),
        (_, Some(hi)) if value > hi => Some(hi),
        _ => None,
    };

    if let Some(new) = clamped {
        if held_count && let Some(largest) = max && value > largest {
            diags.fatal(format!("`{path} = {value}` in {} cannot be held as a count; its largest allowed value is {largest}. Fix the configuration before restarting.", entry.origin.describe()));
            return;
        }
        diags.warn(format!(
            "Value '{path} = {value}' out of range in {}. Clamped to {new}.",
            entry.origin.describe()
        ));
        entry.node = Node::Scalar(Scalar::Integer(new));
    }
}

fn apply_defaults(table: &mut Table, fields: &'static [Field]) {
    for f in fields {
        if let Ty::Table(sub) = &f.ty {
            let entry = table
                .entry(f.key.to_string())
                .or_insert_with(|| Entry::new(Node::Table(Table::new()), Origin::builtin()));
            if let Node::Table(inner) = &mut entry.node {
                apply_defaults(inner, sub);
            }
            continue;
        }

        let Some(default) = f.default else { continue };
        if table.contains_key(f.key) {
            continue;
        }

        let node = match default {
            DefaultVal::Str(s) => Node::Scalar(Scalar::String(s.to_string())),
            DefaultVal::Int(i) => Node::Scalar(Scalar::Integer(i)),
            DefaultVal::Bool(b) => Node::Scalar(Scalar::Boolean(b)),
            DefaultVal::StrList(items) => Node::Array(
                items
                    .iter()
                    .map(|item| Node::Scalar(Scalar::String(item.to_string())))
                    .collect(),
            ),
            DefaultVal::IntList(items) => Node::Array(
                items
                    .iter()
                    .map(|item| Node::Scalar(Scalar::Integer(*item as i64)))
                    .collect(),
            ),
        };
        table.insert(f.key.to_string(), Entry::new(node, Origin::builtin()));
    }
}

pub fn defaults() -> Table {
    let mut table = Table::new();
    apply_defaults(&mut table, super::schema::ROOT);
    table
}

#[cfg(test)]
mod finite_float_tests {
    use super::*;
    use crate::config::{Layer, load, merge, schema};

    fn diagnosed(raw: &str) -> String {
        let mut diags = Diagnostics::new();
        let path = std::path::Path::new("<test>");
        let parsed = load::parse_str(Layer::Project, path, raw, &mut diags)
            .map(|parsed| parsed.table)
            .unwrap_or_default();
        let mut table = Table::new();
        merge::merge_table(&mut table, parsed, "", &mut diags);
        validate(&mut table, schema::ROOT, &mut diags);
        diags
            .items()
            .iter()
            .map(|d| d.message.clone())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_file_permissions_value_the_daemon_will_not_use_is_named_when_the_configuration_loads() {
        let named = |tag: &str, mode: &str| {
            let root = crate::storage::scratch::root().join(format!("file-permissions-named-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
            for layer in ["system", "user", "project"] {
                std::fs::create_dir_all(root.join(layer)).unwrap();
            }
            std::fs::write(root.join("system").join(load::CONFIG_FILE), format!("file_permissions = \"{mode}\"\n")).unwrap();
            let loaded = crate::config::load(&load::Paths { system_dir: root.join("system"), user_dir: root.join("user"), project_dir: root.join("project") });
            let _ = std::fs::remove_dir_all(&root);
            let config = loaded.expect("the configuration loads");
            config.diagnostics().items().iter().map(|said| said.message.clone()).filter(|said| said.contains("file_permissions")).collect::<Vec<_>>()
        };
        let kept = named("kept", "0640");
        assert!(kept.is_empty(), "the control failed: an accepted mode was reported: {kept:?}");
        let refused = named("refused", "0660");
        assert!(
            refused.len() == 1 && refused[0].contains("0600") && refused[0].contains("0640"),
            "a file_permissions the daemon refuses loads with no word, so data files are made 0600 and the operator who set 0660 is never told: {refused:?}"
        );
    }

    #[test]
    fn does_the_container_capability_guard_reject_unlisted_additions() {
        assert!(diagnosed("[limits]\ncontainer_cap_add=['SYS_ADMIN']\n").contains("container_cap_add"));
        assert!(diagnosed("[limits]\ncontainer_cap_add=['CHOWN','SETUID','SETGID','NET_BIND_SERVICE','DAC_OVERRIDE','FOWNER']\n").is_empty());
    }

    #[test]
    fn a_configured_float_that_is_not_a_number_is_refused_before_anything_reads_it() {
        for spelling in ["nan", "inf", "-inf"] {
            let said = diagnosed(&format!("[model]\ntemperature = {spelling}\n"));
            assert!(
                said.contains("finite"),
                "`temperature = {spelling}` was accepted, so it reaches a provider \
                 as a null the far side reads as no temperature at all: {said}"
            );
        }
    }

    #[test]
    fn a_restart_backoff_that_is_empty_or_negative_is_refused_and_a_zero_wait_is_taken() {
        assert!(diagnosed("[plugin_restart]\nbackoff_seconds = []\n").contains("empty list"));
        assert!(diagnosed("[plugin_restart]\nbackoff_seconds = [4, -2]\n").contains("holds -2"));
        let taken = diagnosed("[plugin_restart]\nbackoff_seconds = [0, 5]\n");
        assert!(!taken.contains("backoff_seconds"), "a zero wait was refused: {taken}");
    }

    #[test]
    fn a_configured_float_that_is_a_number_is_taken() {
        let said = diagnosed("[model]\ntemperature = 0.2\n");
        assert!(
            !said.contains("finite"),
            "a real temperature was refused, so the refusals above prove nothing: \
             {said}"
        );
    }
}

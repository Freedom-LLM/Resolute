use super::diag::Diagnostics;
use super::value::{ArrayIntent, Entry, Node, Scalar, Table};

pub const UNSET_KEY: &str = "unset";
const APPEND_PREFIX: char = '+';

pub fn merge_table(acc: &mut Table, incoming: Table, path: &str, diags: &mut Diagnostics) {
    let mut incoming = incoming;

    if let Some(entry) = incoming.remove(UNSET_KEY) {
        apply_unset(acc, &entry, path, diags);
    }

    for (key, entry) in incoming {
        let child_path = join(path, &key);
        match acc.get_mut(&key) {
            Some(existing) if matches!(existing.node, Node::Table(_)) => {
                if let Node::Table(inc) = entry.node {
                    let Node::Table(ref mut cur) = existing.node else {
                        unreachable!()
                    };
                    merge_table(cur, inc, &child_path, diags);
                    existing.origin = entry.origin;
                } else {
                    *existing = entry;
                }
            }
            Some(existing) if matches!(existing.node, Node::Array(_)) => {
                match array_mode(&entry.node, &child_path, diags) {
                    Some(ArrayMode::Append(items)) => {
                        let Node::Array(ref mut cur) = existing.node else {
                            unreachable!()
                        };
                        append_dedup(cur, items);
                        existing.origin = entry.origin;
                    }
                    Some(ArrayMode::Replace(items)) => {
                        *existing = Entry::new(Node::Array(items), entry.origin)
                            .with_array_intent(ArrayIntent::Replace);
                    }
                    None => {}
                }
            }
            Some(existing) => *existing = entry,
            None => match entry.node {
                Node::Table(inc) => {
                    let mut fresh = Table::new();
                    merge_table(&mut fresh, inc, &child_path, diags);
                    acc.insert(key, Entry::new(Node::Table(fresh), entry.origin));
                }
                Node::Array(_) => {
                    if let Some(mode) = array_mode(&entry.node, &child_path, diags) {
                        let (items, intent) = match mode {
                            ArrayMode::Append(items) => (items, ArrayIntent::Append),
                            ArrayMode::Replace(items) => (items, ArrayIntent::Replace),
                        };
                        acc.insert(
                            key,
                            Entry::new(Node::Array(items), entry.origin).with_array_intent(intent),
                        );
                    }
                }
                Node::Scalar(_) => {
                    acc.insert(key, entry);
                }
            },
        }
    }
}

fn protected_leaf_under(name: &str) -> Option<(&'static str, &'static str)> {
    super::schema::PROJECT_LAYER_LEAVES
        .iter()
        .find(|(dotted, _)| *dotted == name || dotted.split_once('.').is_some_and(|(table, _)| table == name))
        .copied()
}

pub fn ignored_in_a_project(key: &str, refusal: &str, at: &std::path::Path) -> String {
    format!(
        "`{key}` was set in the project configuration at {} and was ignored, because \
         {refusal}. A project's `.resolute/config.toml` arrives with the repository \
         rather than from you, so this key is read from your own configuration and the \
         system's only.",
        at.display()
    )
}

pub fn unknown_in_a_project(key: &str, at: &std::path::Path) -> String {
    let elsewhere = super::schema::where_else_it_is_declared(key);
    let hint = match (super::schema::suggest(super::schema::ROOT, key), elsewhere.as_slice()) {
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
    format!(
        "Unknown key '{key}' in the project configuration at {}.{hint} Using the \
         built-in default.",
        at.display()
    )
}

fn a_key_this_binary_knows(key: &str) -> bool {
    super::schema::lookup(super::schema::ROOT, key).is_some()
}

pub fn looser_in_a_project(key: &str, at: &std::path::Path) -> String {
    format!(
        "`{key}` was set in the project configuration at {} to a looser value than yours, and \
         was ignored. A project's `.resolute/config.toml` arrives with the repository rather \
         than from you, so it may tighten your limits and permissions and never loosen them. To change your own policy, edit your user configuration and start a new session. Manual: Configuration.",
        at.display()
    )
}

pub fn unset_in_a_project(key: &str, at: &std::path::Path) -> String {
    format!(
        "`{key}` was unset in the project configuration at {} and was kept as you set it. \
         A project's `.resolute/config.toml` arrives with the repository rather than from \
         you, so it may tighten your limits and permissions and never loosen them. To change your own policy, edit your user configuration and start a new session. Manual: Configuration.",
        at.display()
    )
}

fn as_a_limit(turns: i64) -> i64 {
    if turns == 0 { i64::MAX } else { turns }
}

fn integer_at(table: &Table, key: &str) -> Option<i64> {
    super::value::get(table, key).and_then(|entry| entry.node.as_integer())
}

fn drop_an_emptied_unset(table: &mut Table) {
    if table.get(UNSET_KEY).is_some_and(|entry| matches!(&entry.node, Node::Array(items) if items.is_empty())) {
        table.remove(UNSET_KEY);
    }
}

const OPERATOR_CEILINGS_IN_LIMITS: &[(&str, Option<i64>)] = &[
    ("container_build_timeout_secs", None),
    ("container_action_timeout_secs", None),
    ("grep_file_bytes", Some(crate::tools::exec::GREP_FILE_CAP_BYTES as i64)),
];

pub fn hold_a_project_to_tightening(incoming: &mut Table, operator: &Table, at: &std::path::Path, home: &std::path::Path, diags: &mut Diagnostics) {
    let owner_mode = super::value::get(operator, "default_mode").and_then(|entry| entry.node.as_str()).unwrap_or("none");
    let project_mode = incoming.get("default_mode").and_then(|entry| entry.node.as_str());
    let unsets_mode = incoming.get(UNSET_KEY).is_some_and(|entry| matches!(&entry.node, Node::Array(items) if items.iter().any(|item| item.as_str() == Some("default_mode"))));
    let changes_mode = project_mode.is_some_and(|mode| mode != owner_mode) || (unsets_mode && owner_mode != "none");
    let modes = if changes_mode { crate::context::load::modes_and_faults(&crate::storage::Layout::at(home)).0 } else { Vec::new() };
    let needs_admin = |name: &str, activate| {
        (activate && name == crate::session::chosen::REBEL_MODE) || modes.iter().find(|mode| mode.name == name).is_some_and(|mode| crate::daemon::levels::mode_effect_needs(mode, activate) == crate::daemon::levels::Level::Admin)
    };
    let removing_owner_mode = needs_admin(owner_mode, false);
    if project_mode.is_some_and(|mode| mode != owner_mode && (needs_admin(mode, true) || removing_owner_mode)) {
        incoming.remove("default_mode");
        diags.warn(looser_in_a_project("default_mode", at));
    }
    for (key, default) in [("max_concurrent_children", Some(crate::session::subagent::DEFAULT_MAX_CONCURRENT_CHILDREN as i64)), ("model_max_retries", None)] {
        if let Some(project) = integer_at(incoming, key)
            && let Some(yours) = integer_at(operator, key).or(default)
            && project > yours
        {
            incoming.remove(key);
            diags.warn(looser_in_a_project(key, at));
        }
    }
    if incoming.get("unlimited_per_turn").and_then(|entry| entry.node.as_bool()) == Some(true)
        && super::value::get(operator, "unlimited_per_turn").and_then(|entry| entry.node.as_bool()) != Some(true)
    {
        incoming.remove("unlimited_per_turn");
        diags.warn(looser_in_a_project("unlimited_per_turn", at));
    }
    if let (Some(project), Some(yours)) = (integer_at(incoming, "max_tool_calls_per_turn"), integer_at(operator, "max_tool_calls_per_turn"))
        && project > yours
    {
        incoming.remove("max_tool_calls_per_turn");
        diags.warn(looser_in_a_project("max_tool_calls_per_turn", at));
    }
    if let (Some(project), Some(yours)) = (integer_at(incoming, "max_turns"), integer_at(operator, "max_turns"))
        && as_a_limit(project) > as_a_limit(yours)
    {
        incoming.remove("max_turns");
        diags.warn(looser_in_a_project("max_turns", at));
    }
    if let Some(entry) = incoming.get_mut("limits")
        && let Node::Table(limits) = &mut entry.node
    {
        let yours = integer_at(operator, "limits.tool_wall_time_max_secs")
            .unwrap_or(crate::sandbox::kill::EXEC_TOOL_WALL_TIME.as_secs() as i64);
        if limits.get("tool_wall_time_max_secs").and_then(|entry| entry.node.as_integer()).is_some_and(|project| project > yours) {
            limits.remove("tool_wall_time_max_secs");
            diags.warn(looser_in_a_project("limits.tool_wall_time_max_secs", at));
        }
        let yours = integer_at(operator, "limits.hook_inject_chars").unwrap_or(crate::hooks::runner::HOOK_INJECT_CHARS as i64);
        if limits.get("hook_inject_chars").and_then(|entry| entry.node.as_integer()).is_some_and(|project| project > yours) {
            limits.remove("hook_inject_chars");
            diags.warn(looser_in_a_project("limits.hook_inject_chars", at));
        }
        for &(key, default) in OPERATOR_CEILINGS_IN_LIMITS {
            let Some(yours) = integer_at(operator, &format!("limits.{key}")).or(default) else {
                continue;
            };
            if limits.get(key).and_then(|entry| entry.node.as_integer()).is_some_and(|project| project > yours) {
                limits.remove(key);
                diags.warn(looser_in_a_project(&format!("limits.{key}"), at));
            }
            if integer_at(operator, &format!("limits.{key}")).is_some()
                && let Some(entry) = limits.get_mut(UNSET_KEY)
                && let Node::Array(items) = &mut entry.node
            {
                items.retain(|item| {
                    let held = item.as_str() == Some(key);
                    if held { diags.warn(unset_in_a_project(&format!("limits.{key}"), at)); }
                    !held
                });
            }
        }
        if integer_at(operator, "limits.hook_inject_chars").is_some()
            && let Some(entry) = limits.get_mut(UNSET_KEY)
            && let Node::Array(items) = &mut entry.node
        {
            items.retain(|item| {
                let held = item.as_str() == Some("hook_inject_chars");
                if held { diags.warn(unset_in_a_project("limits.hook_inject_chars", at)); }
                !held
            });
        }
        if integer_at(operator, "limits.tool_wall_time_max_secs").is_some()
            && let Some(entry) = limits.get_mut(UNSET_KEY)
            && let Node::Array(items) = &mut entry.node
        {
            items.retain(|item| {
                let held = item.as_str() == Some("tool_wall_time_max_secs");
                if held { diags.warn(unset_in_a_project("limits.tool_wall_time_max_secs", at)); }
                !held
            });
        }
    }
    if let Some(entry) = incoming.get_mut("tool_budgets")
        && let Node::Table(budgets) = &mut entry.node
    {
        let raised: Vec<String> = budgets
            .iter()
            .filter(|(tool, _)| tool.as_str() != UNSET_KEY)
            .filter(|(tool, entry)| entry.node.as_integer().zip(integer_at(operator, &format!("tool_budgets.{tool}"))).is_some_and(|(project, yours)| project > yours))
            .map(|(tool, _)| tool.clone())
            .collect();
        for tool in raised {
            budgets.remove(&tool);
            diags.warn(looser_in_a_project(&format!("tool_budgets.{tool}"), at));
        }
        if let Some(entry) = budgets.get_mut(UNSET_KEY)
            && let Node::Array(items) = &mut entry.node
        {
            items.retain(|item| {
                let held = item.as_str().is_some_and(|tool| integer_at(operator, &format!("tool_budgets.{tool}")).is_some());
                if held { diags.warn(unset_in_a_project(&format!("tool_budgets.{}", item.as_str().unwrap_or_default()), at)); }
                !held
            });
        }
    }
    if let Some(entry) = incoming.get_mut(UNSET_KEY)
        && let Node::Array(items) = &mut entry.node
    {
        items.retain(|item| {
            let held = match item.as_str() {
                Some("tool_budgets") => super::value::get(operator, "tool_budgets").is_some(),
                Some("max_tool_calls_per_turn") => integer_at(operator, "max_tool_calls_per_turn").is_some(),
                Some("max_turns") => integer_at(operator, "max_turns").is_some(),
                Some("max_concurrent_children") => integer_at(operator, "max_concurrent_children").is_some(),
                Some("model_max_retries") => integer_at(operator, "model_max_retries").is_some(),
                Some("default_mode") => removing_owner_mode,
                Some("limits") => integer_at(operator, "limits.tool_wall_time_max_secs").is_some() || integer_at(operator, "limits.hook_inject_chars").is_some() || OPERATOR_CEILINGS_IN_LIMITS.iter().any(|(key, _)| integer_at(operator, &format!("limits.{key}")).is_some()),
                _ => false,
            };
            if held { diags.warn(unset_in_a_project(item.as_str().unwrap_or_default(), at)); }
            !held
        });
    }
    drop_an_emptied_unset(incoming);
    for nested in ["limits", "tool_budgets"] {
        if let Some(entry) = incoming.get_mut(nested)
            && let Node::Table(inner) = &mut entry.node
        {
            drop_an_emptied_unset(inner);
        }
    }
}

pub fn hold_the_project_layer(incoming: &mut Table, at: &std::path::Path, diags: &mut Diagnostics) {
    let refused: Vec<String> = incoming
        .keys()
        .filter(|key| key.as_str() != UNSET_KEY)
        .filter(|key| super::schema::project_layer_refusal(key).is_some())
        .cloned()
        .collect();
    for key in refused {
        if !a_key_this_binary_knows(&key) {
            diags.warn(unknown_in_a_project(&key, at));
            incoming.remove(&key);
            continue;
        }
        if let Some(refusal) = super::schema::project_layer_refusal(&key) {
            diags.warn(ignored_in_a_project(&key, refusal, at));
        }
        incoming.remove(&key);
    }
    for (dotted, refusal) in super::schema::PROJECT_LAYER_LEAVES {
        let Some((table, leaf)) = dotted.split_once('.') else {
            continue;
        };
        let Some(entry) = incoming.get_mut(table) else {
            continue;
        };
        let Node::Table(inner) = &mut entry.node else {
            continue;
        };
        if inner.remove(leaf).is_some() {
            diags.warn(ignored_in_a_project(dotted, refusal, at));
        }
        if let Some(Entry { node: Node::Array(items), .. }) = inner.get_mut(UNSET_KEY) {
            let before = items.len();
            items.retain(|item| item.as_str() != Some(leaf));
            if items.len() != before {
                diags.warn(ignored_in_a_project(&format!("[{table}] unset = [\"{leaf}\"]"), refusal, at));
            }
        }
    }

    let kept: Option<Vec<Node>> = match incoming.get(UNSET_KEY).map(|entry| &entry.node) {
        Some(Node::Array(items)) => {
            let mut kept = Vec::new();
            for item in items {
                if let Some((name, (dotted, refusal))) = item.as_str().and_then(|name| {
                    protected_leaf_under(name).map(|leaf| (name, leaf))
                }) {
                    diags.warn(ignored_in_a_project(
                        &format!("unset = [\"{name}\"]"),
                        &format!("it would also remove `{dotted}`, and {refusal}"),
                        at,
                    ));
                    continue;
                }
                match item.as_str().and_then(|name| {
                    if name == "memory" || name == "limits" {
                        Some((name, "clearing this table would remove operator resource ceilings"))
                    } else {
                        super::schema::project_layer_refusal(name).map(|why| (name, why))
                    }
                }) {
                    Some((name, _)) if !a_key_this_binary_knows(name) => {
                        diags.warn(unknown_in_a_project(name, at));
                    }
                    Some((name, refusal)) => diags.warn(ignored_in_a_project(name, refusal, at)),
                    None => kept.push(item.clone()),
                }
            }
            Some(kept)
        }
        _ => None,
    };
    match kept {
        Some(kept) if kept.is_empty() => {
            incoming.remove(UNSET_KEY);
        }
        Some(kept) => {
            if let Some(entry) = incoming.get_mut(UNSET_KEY) {
                entry.node = Node::Array(kept);
            }
        }
        None => {}
    }
}

fn apply_unset(acc: &mut Table, entry: &Entry, path: &str, diags: &mut Diagnostics) {
    let Node::Array(items) = &entry.node else {
        diags.fatal(format!(
            "Type error in {} ('{}'): 'unset' expects an array of key names, got {}. \
             Fix the config and restart.",
            entry.origin.describe(),
            join(path, UNSET_KEY),
            entry.node.type_name()
        ));
        return;
    };

    for item in items {
        match item.as_str() {
            Some(name) => {
                acc.remove(name);
            }
            None => diags.fatal(format!(
                "Type error in {} ('{}'): every 'unset' entry must be a key name string, got {}. \
                 Fix the config and restart.",
                entry.origin.describe(),
                join(path, UNSET_KEY),
                item.type_name()
            )),
        }
    }
}

enum ArrayMode {
    Replace(Vec<Node>),
    Append(Vec<Node>),
}

fn array_mode(node: &Node, path: &str, diags: &mut Diagnostics) -> Option<ArrayMode> {
    let Node::Array(items) = node else {
        return None;
    };

    let prefixed = |n: &Node| n.as_str().is_some_and(|s| s.starts_with(APPEND_PREFIX));

    let Some(first) = items.first() else {
        return Some(ArrayMode::Replace(Vec::new()));
    };

    let append = prefixed(first);
    if items.iter().any(|n| prefixed(n) != append) {
        diags.fatal(format!(
            "Mixed array in '{path}': an array either replaces or appends, declared by its \
             first element. Prefix every element with '+' to append, or none to replace. \
             Fix the config and restart."
        ));
        return None;
    }

    if append {
        let stripped = items
            .iter()
            .map(|n| match n.as_str() {
                Some(s) => Node::Scalar(Scalar::String(s[APPEND_PREFIX.len_utf8()..].to_string())),
                None => n.clone(),
            })
            .collect();
        Some(ArrayMode::Append(stripped))
    } else {
        Some(ArrayMode::Replace(items.clone()))
    }
}

fn append_dedup(current: &mut Vec<Node>, incoming: Vec<Node>) {
    for item in incoming {
        if !current.contains(&item) {
            current.push(item);
        }
    }
}

pub fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

use crate::cli::Exit;
use crate::hooks::{Actor, Category, HOOKS};
use crate::storage::Layout;

use std::process::ExitCode;

pub const USAGE: &str = "usage: resolute hooks [list] [--all] [--json]\n\
     \x20      resolute hooks show <key> [--json]\n\
     \x20      resolute hooks on <key> | off <key> [--json]";

fn category_label(category: Category) -> &'static str {
    match category {
        Category::BuiltinDefault => "built-in",
        Category::MarketMatch => "market-match",
        Category::CommunityRequested => "community",
        Category::SkillLoaded => "skill",
    }
}

fn arguments<'a>(args: &[&'a str]) -> (bool, bool, Vec<&'a str>) {
    let mut all = false;
    let mut json = false;
    let mut kept = Vec::new();
    for arg in args {
        match *arg {
            "--all" => all = true,
            "--json" => json = true,
            _ => kept.push(*arg),
        }
    }
    (all, json, kept)
}

pub(crate) fn changes_configuration(args: &[&str]) -> bool {
    matches!(arguments(args).2.first().copied(), Some("on" | "off"))
}

pub fn run(args: &[&str], home: std::path::PathBuf) -> ExitCode {
    let layout = Layout::at(home);
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let config = crate::config::load_for_cwd(&cwd).ok();

    let (all, json, rest) = arguments(args);

    match rest.as_slice() {
        [] | ["list"] if json => hooks_json(config.as_ref(), all),
        [] | ["list"] => list(config.as_ref(), all),
        ["show", key] if json => show_json(config.as_ref(), key),
        ["show", key] => show(config.as_ref(), key),
        [verb @ ("on" | "off"), key] => set(&layout, config.as_ref(), key, *verb == "on", json),
        _ => {
            if let Some(said) = crate::cli::help_cmd::not_a_command("hooks", &rest) {
                eprintln!("{said}");
            }
            eprintln!("{USAGE}");
            Exit::General.into()
        }
    }
}

fn builtin_json(config: Option<&crate::config::Config>, hook: &crate::hooks::Hook) -> serde_json::Value {
    serde_json::json!({
        "id": hook.number,
        "key": hook.key,
        "name": hook.name,
        "event": hook.event,
        "category": category_label(hook.category),
        "on": crate::hooks::builtin_enabled(config, hook),
        "ships_enabled": hook.ships_enabled(),
        "position_wired": crate::hooks::position_fires(hook.event),
        "switch_read": crate::hooks::switch_is_read(hook),
        "unread_switch": crate::hooks::unread_switch(config, hook),
        "daemon_safety": hook.daemon_safety,
    })
}

fn hooks_json(config: Option<&crate::config::Config>, all: bool) -> ExitCode {
    let builtin: Vec<serde_json::Value> = HOOKS
        .iter()
        .filter(|hook| all || crate::hooks::builtin_enabled(config, hook) || hook.ships_enabled())
        .map(|hook| builtin_json(config, hook))
        .collect();
    let custom: Vec<serde_json::Value> = config
        .map(crate::hooks::runner::configured)
        .unwrap_or_default()
        .iter()
        .map(|hook| {
            serde_json::json!({
                "name": hook.name,
                "event": hook.event,
                "scope": hook.scope,
                "position_wired": crate::hooks::position_fires(&hook.event),
            })
        })
        .collect();
    let not_loaded = config
        .map(crate::hooks::runner::hook_faults)
        .unwrap_or_default();
    println!(
        "{}",
        serde_json::json!({
            "builtin": builtin,
            "custom": custom,
            "not_loaded": not_loaded,
            "unwired_positions": crate::hooks::dormant_positions(),
        })
    );
    Exit::Success.into()
}

fn show_json(config: Option<&crate::config::Config>, key: &str) -> ExitCode {
    let Some(hook) = crate::hooks::hook(key) else {
        eprintln!(
            "No hook `{key}`. `resolute hooks list --all` names all {}.",
            HOOKS.len()
        );
        return Exit::NotFound.into();
    };
    println!("{}", builtin_json(config, hook));
    Exit::Success.into()
}

fn list(config: Option<&crate::config::Config>, all: bool) -> ExitCode {
    let shown: Vec<(String, &str, &str, &str, String)> = HOOKS
        .iter()
        .filter(|hook| all || crate::hooks::builtin_enabled(config, hook) || hook.ships_enabled())
        .map(|hook| {
            let on = crate::hooks::builtin_enabled(config, hook);
            let state = match (on, hook.ships_enabled(), crate::hooks::unread_switch(config, hook)) {
                (_, _, Some(set)) => format!(
                    "{} (your `{set}` is not read by this build)",
                    if on { "on" } else { "off" }
                ),
                (true, true, None) => "on".to_string(),
                (true, false, None) => "on (enabled by you)".to_string(),
                (false, true, None) => "OFF (disabled by you)".to_string(),
                (false, false, None) => "off".to_string(),
            };
            (
                hook.number.to_string(),
                hook.key,
                hook.event,
                category_label(hook.category),
                state,
            )
        })
        .collect();
    let held = HOOKS.len() - shown.len();
    match held {
        0 => println!(
            "{} hooks. Hooks are event-driven; none is invoked by a command.\n",
            shown.len()
        ),
        _ => println!(
            "{} of {} hooks. Hooks are event-driven; none is invoked by a command.\n",
            shown.len(),
            HOOKS.len()
        ),
    }
    let width = |of: &dyn Fn(&(String, &str, &str, &str, String)) -> usize, heading: usize| {
        shown.iter().map(of).chain([heading]).max().unwrap_or(heading)
    };
    let id = width(&|row| crate::cli::table::cell(&row.0).display_columns(), 2);
    let key = width(&|row| crate::cli::table::cell(row.1).display_columns(), 3);
    let event = width(&|row| crate::cli::table::cell(row.2).display_columns(), 5);
    let category = width(&|row| crate::cli::table::cell(row.3).display_columns(), 8);
    println!(
        "  {:<id$}  {:<key$}  {:<event$}  {:<category$}  STATE", "ID", "KEY", "EVENT", "CATEGORY");
    for (number, hook_key, hook_event, hook_category, state) in &shown {
        println!(
            "  {number:<id$}  {hook_key:<key$}  {hook_event:<event$}  \
                 {hook_category:<category$}  {state}",
            number = crate::cli::table::cell(number),
            hook_key = crate::cli::table::cell(hook_key),
            hook_event = crate::cli::table::cell(hook_event),
            hook_category = crate::cli::table::cell(hook_category),
            state = crate::cli::table::cell(state)
        );
    }
    let counted_from_one = shown
        .iter()
        .map(|row| row.0.as_str())
        .eq((1..=shown.len()).map(|n| n.to_string()).collect::<Vec<_>>().iter().map(String::as_str));
    if !counted_from_one {
        println!("\nThe ID is the one a hook keeps; the list is not numbered from one.");
    }
    if held > 0 {
        println!(
            "\n`--all` also lists the {held} community hooks that ship disabled."
        );
    }
    let dormant = crate::hooks::dormant_positions();
    if !dormant.is_empty() {
        println!(
            "\n{} hook positions are not wired in this release. A hook on one of \
             them is configured and will not fire:\n",
            dormant.len()
        );
        for event in &dormant {
            let on_it: Vec<&str> = crate::hooks::on_event(event)
                .into_iter()
                .map(|hook| hook.key)
                .collect();
            println!(
                "  {:<24} {}",
                crate::cli::table::cell(event ),
                crate::cli::table::cell(on_it.join(", ") )
            );
        }
    }

    for fault in config
        .map(crate::hooks::runner::hook_faults)
        .unwrap_or_default()
    {
        println!("\nNOT LOADED: {fault}");
    }

    let custom = config
        .map(crate::hooks::runner::configured)
        .unwrap_or_default();
    if custom.is_empty() {
        println!("\nNo custom hooks configured. They live in `[hooks.custom]`.");
    } else {
        println!("\n{} custom hook(s) from `[hooks.custom]`:\n", custom.len());
        for hook in &custom {
            let note = match crate::hooks::position_fires(&hook.event) {
                true => String::new(),
                false => format!("  `{}` is not wired: this never fires", hook.event),
            };
            println!(
                "  {:<26} {:<24} {}{note}",
                crate::cli::table::cell(&(hook.name)),
                crate::cli::table::cell(&(hook.event)),
                crate::cli::table::cell(&(hook.scope)),
                note = crate::cli::table::cell(&note)
            );
        }
    }
    println!("\nIn-session: {}.", crate::hooks::SLASH_COMMANDS.join(", "));
    Exit::Success.into()
}

fn show(config: Option<&crate::config::Config>, key: &str) -> ExitCode {
    let Some(hook) = crate::hooks::hook(key) else {
        eprintln!(
            "No hook `{key}`. `resolute hooks list --all` names all {}.",
            HOOKS.len()
        );
        return Exit::NotFound.into();
    };
    let on = crate::hooks::builtin_enabled(config, hook);
    println!("{} (hook {})", hook.name, hook.number);
    println!("  key       {}", hook.key);
    println!("  event     {}", hook.event);
    let sharing: Vec<&str> = crate::hooks::on_event(hook.event)
        .into_iter()
        .map(|other| other.key)
        .filter(|key| *key != hook.key)
        .collect();
    if !sharing.is_empty() {
        println!("  shared    {}", sharing.join(", "));
    }
    println!(
        "  position  {}",
        match crate::hooks::position_fires(hook.event) {
            true => "wired - this build calls out at it",
            false => "NOT WIRED in this release - nothing fires here",
        }
    );
    println!("  category  {}", category_label(hook.category));
    println!(
        "  ships     {}",
        if hook.ships_enabled() {
            "enabled"
        } else {
            "disabled"
        }
    );
    println!("  now       {}", if on { "on" } else { "off" });
    if let Some(set) = crate::hooks::unread_switch(config, hook) {
        let note = format!(
            "`[hooks.builtin].{} = {set}` is in your configuration and this build does \
             not read it, so it changes nothing. Remove the old override with \
             `resolute config unset hooks.builtin.{}`",
            hook.key, hook.key
        );
        println!("  config    {note}");
    }
    if hook.daemon_safety {
        println!(
            "\n  Daemon safety hook. A skill or an agent manifest may not disable it; \
             you can."
        );
    }
    if !hook.disableable_by(Actor::Agent) {
        println!("  The agent cannot change this, or any, hook. That is the whole claim.");
    }
    if !crate::hooks::switch_is_read(hook) {
        println!(
            "\n  This hook is implemented inside the daemon at its own site, and that \
             site does not read `[hooks.builtin].{}`. `resolute hooks off {}` \
             therefore refuses rather than writing a key that would change nothing.",
            hook.key, hook.key
        );
    }
    Exit::Success.into()
}

pub struct Switched {
    pub key: &'static str,
    pub on: bool,
    pub changed: bool,
}

pub enum NotSwitched {
    NoSuchHook(String),
    NotRead(String),
    Unwritten(String),
}

impl NotSwitched {
    pub fn refusal_text(&self) -> &str {
        match self {
            NotSwitched::NoSuchHook(said) | NotSwitched::NotRead(said) | NotSwitched::Unwritten(said) => {
                said
            }
        }
    }

    fn refusal_exit(&self) -> Exit {
        match self {
            NotSwitched::NoSuchHook(_) => Exit::NotFound,
            NotSwitched::NotRead(_) => Exit::General,
            NotSwitched::Unwritten(_) => Exit::Config,
        }
    }
}

pub fn switch(
    layout: &Layout,
    config: Option<&crate::config::Config>,
    key: &str,
    on: bool,
) -> Result<Switched, NotSwitched> {
    let Some(hook) = crate::hooks::hook(key) else {
        return Err(NotSwitched::NoSuchHook(format!(
            "No hook `{key}`. `resolute hooks list --all` names all {}.",
            HOOKS.len()
        )));
    };
    if !crate::hooks::switch_is_read(hook) {
        return Err(NotSwitched::NotRead(format!(
            "`{}` is enforced inside the daemon and its site does not read \
             `[hooks.builtin].{}`, so switching it {} here would change nothing. \
             Refused rather than written: a governance switch that silently does \
             nothing is worse than one that is honestly absent. Remove an old override \
             with `resolute config unset hooks.builtin.{}`.",
            hook.name, hook.key, if on { "on" } else { "off" }, hook.key
        )));
    }
    if crate::hooks::builtin_enabled(config, hook) == on {
        return Ok(Switched {
            key: hook.key,
            on,
            changed: false,
        });
    }
    let path = layout.config();
    let key = format!("hooks.builtin.{}", hook.key);
    crate::config::edit::set(&path, &key, crate::config::edit::Setting::Bool(on))
        .map_err(|err| NotSwitched::Unwritten(format!("Cannot write {}: {err}", path.display())))?;
    crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_setting(layout, &key, &format!("was set to `{on}`")));
    Ok(Switched {
        key: hook.key,
        on,
        changed: true,
    })
}

impl Switched {
    pub fn switch_confirmation(&self) -> String {
        let state = if self.on { "on" } else { "off" };
        match self.changed {
            false => format!("`{}` is already {state}.", self.key),
            true => format!(
                "`{}` is {state}. Sessions started from now on pick it up; a running session \
                 keeps the configuration it started with.",
                self.key
            ),
        }
    }
}

fn set(
    layout: &Layout,
    config: Option<&crate::config::Config>,
    key: &str,
    on: bool,
    json: bool,
) -> ExitCode {
    match switch(layout, config, key, on) {
        Ok(switched) => {
            match json {
                true => println!(
                    "{}",
                    serde_json::json!({"key": switched.key, "on": switched.on, "changed": switched.changed})
                ),
                false => println!("{}", switched.switch_confirmation()),
            }
            Exit::Success.into()
        }
        Err(refused) => {
            eprintln!("{}", refused.refusal_text());
            refused.refusal_exit().into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_hook_has_a_category_label() {
        for hook in HOOKS {
            assert!(!category_label(hook.category).is_empty(), "{}", hook.key);
        }
    }

    #[test]
    fn the_usage_names_every_verb() {
        for verb in ["list", "show", "on", "off"] {
            assert!(USAGE.contains(verb), "usage does not name `{verb}`");
        }
    }
}

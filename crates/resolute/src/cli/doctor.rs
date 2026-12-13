#[cfg(test)]
#[path = "../../tests/common/enforcement.rs"]
mod lookup_enforcement;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Green,
    Yellow,
    Red,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Green => "GREEN",
            Status::Yellow => "YELLOW",
            Status::Red => "RED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Check {
    pub category: &'static str,
    pub name: &'static str,
    pub green: &'static str,
    pub yellow: &'static str,
    pub red: &'static str,
    pub fixable: Fixable,
    pub red_is_a_fault: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fixable {
    Automatic(&'static str),
    Suggest(&'static str),
    No,
}

pub static CHECKS: &[Check] = &[
    Check {
        category: "Daemon",
        name: "Process running",
        green: "Running",
        yellow: "Starting, running a binary since removed, warning of a low disk or an unwritten log, not started yet, a stale pidfile, or cannot tell",
        red: "N/A",
        fixable: Fixable::Suggest("resolute daemon start"),
        red_is_a_fault: false,
    },
    Check {
        category: "Daemon",
        name: "Config valid",
        green: "Valid",
        yellow: "Unknown keys",
        red: "Parse error",
        fixable: Fixable::Suggest("resolute config check"),
        red_is_a_fault: true,
    },
    Check {
        category: "Daemon",
        name: "Disk space",
        green: "20GB+ free",
        yellow: "N/A",
        red: "Under the 20GB minimum, or under the floor the daemon warns at",
        fixable: Fixable::No,
        red_is_a_fault: false,
    },
    Check {
        category: "Daemon",
        name: "Stores readable",
        green: "Every store readable",
        yellow: "A session log is newer than this binary, or a store does not open, cannot be read, or is newer",
        red: "N/A",
        fixable: Fixable::No,
        red_is_a_fault: false,
    },
    Check {
        category: "Daemon",
        name: "Disk usage",
        green: "Reported by category",
        yellow: "Partly unreadable",
        red: "Unreadable",
        fixable: Fixable::No,
        red_is_a_fault: false,
    },
    Check {
        category: "Daemon",
        name: "File cabinet drawers",
        green: "Each project's drawer follows its folder",
        yellow: "Drawers from before are set aside",
        red: "Never red",
        fixable: Fixable::No,
        red_is_a_fault: false,
    },
    Check {
        category: "Daemon",
        name: "Session count",
        green: "<max",
        yellow: "At max",
        red: "Over max",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Daemon",
        name: "Service unit",
        green: "Starts this binary without filters that block tool namespaces",
        yellow: "Missing, unreadable, or blocks tool namespaces",
        red: "Starts a binary that is not this one",
        fixable: Fixable::Suggest("resolute setup systemd"),
        red_is_a_fault: false,
    },
    Check {
        category: "Daemon",
        name: "Dashboard across restarts",
        green: "The unit keeps the dashboard's listener in its file descriptor store across a restart, or the daemon is not under systemd",
        yellow: "The unit lacks NotifyAccess=main or FileDescriptorStoreMax, so a restart under it frees the dashboard port for a moment; or the unit cannot be read",
        red: "N/A",
        fixable: Fixable::Suggest("resolute setup systemd"),
        red_is_a_fault: false,
    },
    Check {
        category: "Daemon",
        name: "Starts at boot",
        green: "Lingering on, or not under systemd",
        yellow: "Systemd starts the daemon at login, and lingering is off or cannot be read, so it stops at logout and does not start at boot; or only the socket is enabled, so the daemon waits for the first command",
        red: "N/A",
        fixable: Fixable::No,
        red_is_a_fault: false,
    },
    Check {
        category: "Daemon",
        name: "Release check",
        green: "No failed check",
        yellow: "A newer release or a failed check",
        red: "Never red",
        fixable: Fixable::Suggest("resolute update check"),
        red_is_a_fault: false,
    },
    Check {
        category: "Daemon",
        name: "Password recovery",
        green: "No pending password rewrap",
        yellow: "Backup password rewrap is pending",
        red: "N/A",
        fixable: Fixable::No,
        red_is_a_fault: false,
    },
    Check {
        category: "Daemon",
        name: "Stuck records",
        green: "None held",
        yellow: "A tool recovery record cannot be read, so every start names it and keeps it",
        red: "An update or uninstall record cannot be acted on, so it stops starts and updates or holds an agent out",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Sandbox",
        name: "Namespace support",
        green: "All available",
        yellow: "Partial, or not known",
        red: "None",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Sandbox",
        name: "Seccomp support",
        green: "Available",
        yellow: "Partial",
        red: "Unavailable, or a filter that will not install",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Sandbox",
        name: "User namespace",
        green: "Available",
        yellow: "N/A",
        red: "Unavailable",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Sandbox",
        name: "No-new-privileges",
        green: "Set on every tool process",
        yellow: "Not set",
        red: "N/A",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Sandbox",
        name: "Resource limits",
        green: "Enforced",
        yellow: "Partial or not enforced",
        red: "N/A",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Sandbox",
        name: "Tool memory cap",
        green: "Memory controller delegated",
        yellow: "Memory cap cannot be enforced on this host",
        red: "N/A",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Sandbox",
        name: "Plugin confinement",
        green: "Declared scopes enforced",
        yellow: "Not enforced on this host, or a plugin runs unconfined",
        red: "N/A",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Sandbox",
        name: "Network egress",
        green: "Enforced for tools",
        yellow: "Not enforced for tools",
        red: "N/A",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Sandbox",
        name: "Classifier cache",
        green: "Readable and writable, or not written yet",
        yellow: "N/A",
        red: "Cannot be read or written",
        fixable: Fixable::Suggest("resolute cache clear"),
        red_is_a_fault: true,
    },
    Check {
        category: "Sandbox",
        name: "Shell",
        green: "bash is on PATH",
        yellow: "N/A",
        red: "No bash on PATH, so the Bash and Process tools refuse every call",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Model",
        name: "Backend reachable",
        green: "Connected",
        yellow: "Degraded",
        red: "Unreachable",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Model",
        name: "Model configured",
        green: "Configured",
        yellow: "Default only",
        red: "None",
        fixable: Fixable::Suggest("resolute setup model"),
        red_is_a_fault: true,
    },
    Check {
        category: "Model",
        name: "License class",
        green: "Assigned",
        yellow: "Partial",
        red: "None",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Memory",
        name: "Data dir writable",
        green: "Writable",
        yellow: "Not created yet",
        red: "Read-only or error",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Memory",
        name: "MEMORY.md index",
        green: "Readable, or not written yet",
        yellow: "N/A",
        red: "Corrupt",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Network",
        name: "DNS resolution",
        green: "Working",
        yellow: "Slow",
        red: "Failed",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Network",
        name: "Dashboard home address",
        green: "Not asked for, or found",
        yellow: "`dashboard.bind = \"home\"` and no home-network address found, so the dashboard stays on this machine",
        red: "Never red",
        fixable: Fixable::Suggest("resolute config set dashboard.bind <address>"),
        red_is_a_fault: false,
    },
    Check {
        category: "Network",
        name: "Dashboard firewall",
        green: "Port open, or this machine only",
        yellow: "An active firewall drops the dashboard port, or whether it does could not be told without root",
        red: "Never red",
        fixable: Fixable::No,
        red_is_a_fault: false,
    },
    Check {
        category: "Platform",
        name: "Bot connections",
        green: "Connected",
        yellow: "Disconnected",
        red: "Error",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "MCP",
        name: "Network admission",
        green: "Readable and deliberate",
        yellow: "Network access is off",
        red: "Admission state or trusted networks cannot be read",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "MCP",
        name: "Connected servers",
        green: "All connected",
        yellow: "Some disconnected",
        red: "None configured",
        fixable: Fixable::Suggest("resolute mcp reconnect <name>"),
        red_is_a_fault: false,
    },
    Check {
        category: "MCP",
        name: "Prompt policy",
        green: "Every server prompts",
        yellow: "Some servers never prompt",
        red: "N/A",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "MCP",
        name: "Process argument privacy",
        green: "No credentials in arguments",
        yellow: "Configuration unreadable",
        red: "Credential arguments refused",
        fixable: Fixable::Suggest("resolute config check"),
        red_is_a_fault: true,
    },
    Check {
        category: "MCP",
        name: "Configured server confinement",
        green: "No local configured servers",
        yellow: "Local configured servers run unconfined",
        red: "N/A",
        fixable: Fixable::No,
        red_is_a_fault: false,
    },
    Check {
        category: "Dashboard",
        name: "HTTPS",
        green: "Loopback only, or HTTPS",
        yellow: "Plain HTTP on the network by the owner's consent, or the configuration cannot be read",
        red: "Plain HTTP on the network without consent, or a TLS key the daemon refuses",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Skills",
        name: "File triggers",
        green: "Every declared trigger can fire",
        yellow: "A declared trigger is ignored",
        red: "N/A",
        fixable: Fixable::Suggest("resolute skills list"),
        red_is_a_fault: true,
    },
    Check {
        category: "Contributions",
        name: "Signing keys",
        green: "Present",
        yellow: "Incomplete",
        red: "Absent",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Contributions",
        name: "Package format",
        green: "All on resolute.toml",
        yellow: "Not loadable on this build",
        red: "A manifest this build does not read",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Contributions",
        name: "Agents load",
        green: "Every installed agent loads",
        yellow: "N/A",
        red: "An installed agent cannot be loaded",
        fixable: Fixable::No,
        red_is_a_fault: true,
    },
    Check {
        category: "Tasks",
        name: "Task index",
        green: "Matches the session logs",
        yellow: "Missing or out of step (rebuildable)",
        red: "The index or the session logs could not be read whole",
        fixable: Fixable::Automatic("rebuild the task index from the session logs"),
        red_is_a_fault: true,
    },
    Check {
        category: "Setup",
        name: "Walkthrough",
        green: "Complete",
        yellow: "Never run, or stopped part-way",
        red: "N/A",
        fixable: Fixable::Suggest("resolute setup"),
        red_is_a_fault: true,
    },
];

pub fn landlock_answer(abi: u32) -> (String, bool) {
    match abi {
        3.. => (format!("Landlock ABI {abi}: Landlock confines tool file reads and writes on this host."), true),
        0 => ("Landlock ABI 0: this kernel offers no Landlock, so tool files are confined only where unprivileged user namespaces run. `resolute doctor` says which holds.".to_string(), false),
        _ => (format!("Landlock ABI {abi}: this kernel's Landlock is older than ABI 3, which confining tool files needs, so tool files are confined only where unprivileged user namespaces run. `resolute doctor` says which holds."), false),
    }
}

pub fn categories() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for check in CHECKS {
        if !out.contains(&check.category) {
            out.push(check.category);
        }
    }
    out
}

pub fn check(category: &str, name: &str) -> Option<&'static Check> {
    CHECKS
        .iter()
        .find(|c| c.category == category && c.name == name)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Result_ {
    pub check: &'static Check,
    pub status: Status,
    pub current: String,
}

pub fn summary(results: &[Result_]) -> String {
    let count = |status: Status| results.iter().filter(|r| r.status == status).count();
    format!(
        "{} green, {} yellow, {} red.",
        count(Status::Green),
        count(Status::Yellow),
        count(Status::Red)
    )
}

const DETAIL_AT: usize = 30;
const NARROWEST: usize = 3;
const DETAIL_LEAST: usize = 24;

fn folded(text: &str, first: usize, rest: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut held = String::new();
    let mut room = first.max(1);
    for word in text.split_whitespace() {
        let mut word = word;
        loop {
            let taken = held.chars().count();
            let spacer = usize::from(!held.is_empty());
            if taken + spacer + word.chars().count() <= room {
                if spacer == 1 {
                    held.push(' ');
                }
                held.push_str(word);
                break;
            }
            if !held.is_empty() {
                lines.push(std::mem::take(&mut held));
                room = rest.max(1);
                continue;
            }
            let (head, tail) = word.split_at(
                word.char_indices()
                    .nth(room)
                    .map(|(at, _)| at)
                    .unwrap_or(word.len()),
            );
            lines.push(head.to_string());
            room = rest.max(1);
            word = tail;
        }
    }
    if !held.is_empty() || lines.is_empty() {
        lines.push(held);
    }
    lines
}

pub fn render(results: &[Result_]) -> String {
    render_at(results, crate::cli::ui::term::Size::current().width)
}

pub fn render_at(results: &[Result_], width: usize) -> String {
    let width = width.max(NARROWEST);
    let indent = DETAIL_AT.min(width / 3).max(2);
    let rest = width.saturating_sub(indent).max(1);
    let mut out = String::new();
    for result in results {
        let tail = format!("  expected: {}", result.check.green);
        let room = width
            .saturating_sub(DETAIL_AT + tail.chars().count())
            .max(DETAIL_LEAST);
        let name = result.check.name;
        let status = result.status.as_str();
        let one_line = format!(
            "{status:<6}  {name:<20}  {:<DETAIL_LEAST$}{tail}",
            result.current
        );
        if result.current.chars().count() <= room && one_line.chars().count() <= width {
            out.push_str(&one_line);
            out.push('\n');
            continue;
        }
        let expectation = format!("expected: {}", result.check.green);
        let named = format!("{status:<6}  {name:<20}  {expectation}");
        if named.chars().count() <= width {
            out.push_str(&named);
            out.push('\n');
        } else {
            let head = format!("{status:<6}  {name}");
            let head = match head.chars().count() <= width {
                true => vec![head],
                false => folded(&head, width, rest),
            };
            for line in head {
                out.push_str(&line);
                out.push('\n');
            }
            for line in folded(&expectation, rest, rest) {
                out.push_str(&format!("{:<indent$}{line}\n", ""));
            }
        }
        for line in folded(&result.current, rest, rest) {
            out.push_str(&format!("{:<indent$}{line}\n", ""));
        }
    }
    for line in folded(crate::install::optional::user_install_policy(), width, width) {
        out.push_str(&line);
        out.push('\n');
    }
    for line in folded(&summary(results), width, width) {
        out.push_str(&line);
        out.push('\n');
    }
    out
}

pub fn exit(results: &[Result_]) -> super::Exit {
    if results
        .iter()
        .any(|r| r.status == Status::Red && r.check.red_is_a_fault)
    {
        super::Exit::General
    } else {
        super::Exit::Success
    }
}

pub fn fix(check: &Check) -> Fixable {
    check.fixable
}

pub static CANNOT_FIX: &[&str] = &[
    "kernel namespace unavailability",
    "network issues",
    "corrupt logs",
    "disk full",
];

pub const NEVER_AUTO_CLEANS: &str = "Session data is the operator's: --fix never cleans sessions (resolute sessions clean) or edits config. \
     An unknown or unusable key is ignored; remove it from the file to clear the warning.";

pub static SUPPORT_BUNDLE_FIELDS: &[&str] = &[
    "daemon version",
    "OS",
    "kernel version",
    "config (secrets redacted)",
    "check results",
    "last 100 log lines",
];

pub const BUNDLE_IS_SHAREABLE: &str = "Config secrets: redacted (as in resolute config show).";

pub const SUPPORT_BUNDLE_LOG_LINES: usize = 100;

use std::path::{Path, PathBuf};

use crate::config::{Config, LoadError};
use crate::install::requirements::Survey;
use crate::setup::doctor::Health;
use crate::storage::Layout;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DaemonState {
    Up,
    Starting,
    Down,
    CannotTell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Reached,
    Slow,
    Failed,
    NothingToReach,
}

pub trait Probe {
    fn daemon(&self) -> DaemonState;
    fn resolve(&self, host: Option<&str>) -> Reach;
    fn system_resolves(&self, _host: &str) -> bool { false }
    fn takes_a_connection(&self, backend: Option<(&str, u16)>) -> Reach;
    fn mcp(&self) -> (usize, usize);
    fn models_ollama_lists(&self) -> Option<Vec<String>> {
        None
    }
}

pub struct Env<'a> {
    pub layout: &'a Layout,
    pub project_root: &'a Path,
    pub config: Result<&'a Config, &'a LoadError>,
    pub survey: &'a Survey,
    pub probe: &'a dyn Probe,
}

fn row(
    category: &'static str,
    name: &'static str,
    status: Status,
    current: impl Into<String>,
) -> Result_ {
    Result_ {
        check: check(category, name).expect("every measured check is a declared one"),
        status,
        current: current.into(),
    }
}

pub(crate) fn backup_password_recovery(home: &std::path::Path) -> Result_ {
    match crate::backup::password_change_folders(home) {
        Ok(folders) if folders.is_empty() => row("Daemon", "Password recovery", Status::Green, "none pending"),
        Ok(folders) => row("Daemon", "Password recovery", Status::Yellow, format!("Backup password rewrap pending: {}. Fix: reconnect those folders and check the password again; for a lost folder, resolute backup forget <folder> (user password).", folders.iter().map(|folder| folder.display().to_string()).collect::<Vec<_>>().join(", "))),
        Err(why) => row("Daemon", "Password recovery", Status::Yellow, format!("pending backup password rewrap could not be read: {why}")),
    }
}

fn stuck_records(layout: &Layout, installed: Option<&Path>) -> Result_ {
    let mut held_out = Vec::new();
    let mut named = Vec::new();
    match crate::sandbox::recovery::unreadable_records(layout) {
        Ok(unreadable) => named.extend(unreadable.into_iter().map(|(record, why)| format!("Tool recovery record {} unreadable ({why}); every daemon start names it. Fix: stop any tool it may still run, then `{}`.", record.display(), crate::storage::set_aside_step(&record)))),
        Err(why) => named.push(format!("The tool recovery records could not be listed: {}", crate::storage::obstacle::with_its_repair(&layout.root().join("tool-lifetimes"), why))),
    }
    if let Some((record, why)) = installed.and_then(crate::update::apply::a_stuck_update_record) {
        held_out.push(format!("{why} Update recovery record {} blocks every daemon start and update. Fix: put a trusted release at {}, then `{}`.", record.display(), installed.map(|exe| exe.display().to_string()).unwrap_or_default(), crate::storage::set_aside_step(&record)));
    }
    match crate::agents::uninstall::uninstall_intent_names(layout) {
        Ok((agents, notices)) => {
            held_out.extend(notices);
            held_out.extend(agents.iter().filter_map(|agent| crate::agents::uninstall::read_uninstall_intent(layout, agent).err()));
        }
        Err(why) => held_out.push(why),
    }
    let status = if !held_out.is_empty() { Status::Red } else if !named.is_empty() { Status::Yellow } else { Status::Green };
    match status {
        Status::Green => row("Daemon", "Stuck records", Status::Green, "none"),
        _ => row("Daemon", "Stuck records", status, held_out.into_iter().chain(named).collect::<Vec<_>>().join(" ")),
    }
}

pub fn run(env: &Env) -> Vec<Result_> {
    let mut out = vec![
        daemon_running(env),
        config_valid(env),
        disk_space(env),
        disk_usage(env),
        stores_readable(env),
        cabinet_drawers(env),
        session_count(env),
        service_unit(env),
        dashboard_across_restarts(env),
        match crate::setup::systemd::user_unit_dir() {
            Ok(dir) => starts_at_boot(&crate::setup::systemd::RealHost, &dir, env.layout),
            Err(why) => row("Daemon", "Starts at boot", Status::Red, why),
        },
        release_check(env),
        backup_password_recovery(env.layout.root()),
        stuck_records(env.layout, std::env::current_exe().ok().and_then(|exe| std::fs::canonicalize(exe).ok()).as_deref()),
    ];
    out.extend(sandbox(env));
    out.push(the_classifier_cache(env));
    out.push(shell());
    out.push(backend_reachable(env));
    out.push(model_configured(env));
    out.push(license_class(env));
    out.push(data_dir_writable(env));
    out.push(memory_index(env));
    out.push(dns(env));
    let bind = dashboard_bind(env);
    out.push(dashboard_home_address(&bind, crate::daemon::dashboard::bind_is_home(&bind).then(crate::daemon::home_address::detect_here)));
    out.push(dashboard_firewall(&bind, dashboard_port(env), &crate::setup::firewall::here));
    out.push(platform_bots(env));
    out.push(mcp(env));
    out.push(mcp_network_admission(env));
    out.push(dashboard_https(env));
    out.push(prompt_policy(env));
    out.push(process_argument_privacy(env));
    out.push(configured_server_confinement(env));
    out.push(file_triggers(env));
    out.push(signing_keys(env));
    out.push(contributions(env));
    out.push(agents_load(env));
    out.push(task_index(env));
    out.push(setup_walkthrough(env));
    debug_assert_eq!(out.len(), CHECKS.len());
    out
}

const CANNOT_TELL: &str = "cannot tell (pidfile or its process unreadable by this account)";

const NEVER_STARTED: &str = "not running. Start: resolute daemon start (resolute run also starts it)";

fn down_row(waiting: Option<String>) -> Result_ {
    match waiting {
        Some(unit) => row(
            "Daemon",
            "Process running",
            Status::Green,
            format!("waiting ({unit}.socket listening; systemd starts the daemon on first connection)"),
        ),
        None => row("Daemon", "Process running", Status::Yellow, NEVER_STARTED),
    }
}

fn release_check(env: &Env) -> Result_ {
    if crate::daemon::updates::update_mode(env.config.as_ref().ok().copied()) == Some(crate::daemon::updates::Mode::Off) {
        return row("Daemon", "Release check", Status::Green, "updates off (update.mode)");
    }
    let status = crate::daemon::updates::update_status(env.layout.root(), env.config.as_ref().ok().copied());
    if let Some(why) = status["check_failed"].as_str() {
        let failures = status["check_failures"].as_u64().unwrap_or(0);
        let count = if failures > 0 { format!(" Consecutive failures: {failures}.") } else { String::new() };
        return row("Daemon", "Release check", Status::Yellow, format!("{why}{count} (saved result)"));
    }
    if let Some(available) = status["available"].as_str() {
        return row("Daemon", "Release check", Status::Yellow, format!("Version {available} available. Install: resolute update"));
    }
    if let Some(epoch) = status["checked_at"].as_i64() {
        return row("Daemon", "Release check", Status::Green, format!("last check succeeded at {}. Check now: resolute update check", crate::events::clock::iso8601(epoch)));
    }
    let said = match crate::update::release::compiled_location() {
        None => crate::update::CheckResult::NoLocation.message(),
        Some(_) => "no check recorded. Check now: resolute update check".to_string(),
    };
    row("Daemon", "Release check", Status::Green, said)
}

const NO_USER_MANAGER: &str = "no systemd user manager on this host; no unit. Start: resolute daemon start";

fn starts_at_boot(host: &dyn crate::setup::systemd::SystemdHost, unit_dir: &Path, layout: &Layout) -> Result_ {
    use crate::setup::systemd::{Linger, linger_command, linger_off, linger_unknown};
    let unit = crate::setup::systemd::unit_name_for(layout);
    if !host.detected() || !crate::setup::systemd::starts_at_login_already(host, unit_dir, &unit) {
        return row("Daemon", "Starts at boot", Status::Green, "not under systemd; lingering does not apply");
    }
    if !host.service_starts_at_login(&unit) && host.service_enablement(&unit).as_deref() == Some("enabled-runtime") {
        return row("Daemon", "Starts at boot", Status::Yellow, crate::setup::systemd::enabled_until_the_next_boot(&unit));
    }
    if !host.service_starts_at_login(&unit) {
        return row("Daemon", "Starts at boot", Status::Yellow, format!("only {unit}.socket is enabled, not {unit}.service: the daemon waits for the first command and the dashboard port is closed until then. Fix: resolute setup systemd (answer yes)"));
    }
    match host.linger() {
        Linger::On => row("Daemon", "Starts at boot", Status::Green, crate::setup::systemd::LINGER_ON),
        Linger::Off => row("Daemon", "Starts at boot", Status::Yellow, linger_off(&linger_command())),
        Linger::Unknown(why) => row("Daemon", "Starts at boot", Status::Yellow, linger_unknown(&why, &linger_command())),
    }
}

fn service_unit(env: &Env) -> Result_ {
    let config_home = match crate::setup::systemd::user_unit_dir() {
        Ok(dir) => dir.parent().and_then(Path::parent).map(Path::to_path_buf),
        Err(why) => return row("Daemon", "Service unit", Status::Red, why),
    };
    service_unit_in_search(env, &user_unit_paths(config_home.as_deref()), crate::setup::systemd::SystemdHost::detected(&crate::setup::systemd::RealHost))
}

#[cfg(test)]
fn service_unit_under(env: &Env, config_home: Option<PathBuf>, systemd_here: bool) -> Result_ {
    let search = match config_home {
        Some(dir) => crate::setup::systemd::unit_search(&dir.join("systemd/user")),
        None => crate::setup::systemd::SYSTEM_UNIT_DIRS.iter().map(PathBuf::from).collect(),
    };
    service_unit_in_search(env, &search, systemd_here)
}

fn dashboard_across_restarts(env: &Env) -> Result_ {
    let config_home = match crate::setup::systemd::user_unit_dir() {
        Ok(dir) => dir.parent().and_then(Path::parent).map(Path::to_path_buf),
        Err(why) => return row("Daemon", "Dashboard across restarts", Status::Yellow, why),
    };
    dashboard_across_restarts_in_search(env.layout, &user_unit_paths(config_home.as_deref()), crate::setup::systemd::SystemdHost::detected(&crate::setup::systemd::RealHost))
}

fn what_keeps_a_unit_from_carrying_the_dashboard(files: &[(PathBuf, String)]) -> Vec<&'static str> {
    let last = |wanted: &str| files.iter().flat_map(|(_, text)| unit_service_settings(text)).filter(|(key, _)| key == wanted).map(|(_, value)| value).next_back().filter(|value| !value.is_empty());
    let stored = last("FileDescriptorStoreMax").and_then(|value| value.parse::<u32>().ok()).is_some_and(|most| most > 0);
    let told = last("NotifyAccess").is_none_or(|value| ["main", "exec", "all"].contains(&value.as_str()));
    [(!stored).then_some("FileDescriptorStoreMax above 0"), (!told).then_some("NotifyAccess=main")].into_iter().flatten().collect()
}

fn dashboard_across_restarts_in_search(layout: &Layout, search: &[PathBuf], systemd_here: bool) -> Result_ {
    let own = format!("{}.service", crate::setup::systemd::unit_name_for(layout));
    let Some(unit) = crate::setup::systemd::find_unit(search, &[own.as_str(), "resolute.service"]).filter(|_| systemd_here) else {
        return row("Daemon", "Dashboard across restarts", Status::Green, "not under systemd: a restart hands the dashboard's listener to the daemon it starts");
    };
    let name = unit.file_name().unwrap_or_default().to_string_lossy().to_string();
    let unknown = |why: String| row("Daemon", "Dashboard across restarts", Status::Yellow, format!("{why}, so whether a restart keeps the dashboard's port is unknown. Inspect with systemctl --user cat {name}"));
    let mut files = match std::fs::read_to_string(&unit) {
        Ok(text) => vec![(unit.clone(), text)],
        Err(err) => return unknown(format!("{} could not be read ({err})", unit.display())),
    };
    let dropins = match unit_dropins(search, &name) {
        Ok(paths) => paths,
        Err(err) => return unknown(format!("the drop-ins of {} could not be read ({err})", unit.display())),
    };
    for path in dropins {
        match std::fs::read_to_string(&path) {
            Ok(text) => files.push((path, text)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return unknown(format!("{} could not be read ({err})", path.display())),
        }
    }
    let missing = what_keeps_a_unit_from_carrying_the_dashboard(&files);
    if missing.is_empty() {
        return row("Daemon", "Dashboard across restarts", Status::Green, format!("{} keeps the dashboard's listener in its file descriptor store across a restart", unit.display()));
    }
    row("Daemon", "Dashboard across restarts", Status::Yellow, format!(
        "{} lacks {}, so a restart under it frees the dashboard port for a moment. The restarted dashboard comes back on its old port or stays off and says why, but a program that takes the port in between is what an open page then reaches. Fix: resolute setup systemd",
        unit.display(),
        missing.join(" and ")
    ))
}

fn service_unit_in_search(env: &Env, search: &[PathBuf], systemd_here: bool) -> Result_ {
    let own = format!("{}.service", crate::setup::systemd::unit_name_for(env.layout));
    let unit = crate::setup::systemd::find_unit(search, &[own.as_str(), "resolute.service"]);
    let Some(unit) = unit else {
        if !systemd_here {
            return row("Daemon", "Service unit", Status::Yellow, NO_USER_MANAGER);
        }
        return row("Daemon", "Service unit", Status::Yellow, "no systemd user unit. Write one: resolute setup systemd");
    };
    let text = match std::fs::read_to_string(&unit) {
        Ok(text) => text,
        Err(err) => {
            return row(
                "Daemon",
                "Service unit",
                Status::Yellow,
                format!("{} could not be read ({err}); binary unknown", unit.display()),
            );
        }
    };
    let starts = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("ExecStart="))
        .and_then(crate::setup::systemd::first_exec_word);
    let Some(starts) = starts else {
        return row(
            "Daemon",
            "Service unit",
            Status::Red,
            format!("{} names no binary. Fix: resolute setup systemd", unit.display()),
        );
    };
    let Some(this) = std::env::current_exe().ok().and_then(|exe| std::fs::canonicalize(exe).ok()) else {
        return row(
            "Daemon",
            "Service unit",
            Status::Yellow,
            format!(
                "{} starts {}; this binary's path unreadable, so a match is unknown",
                unit.display(),
                starts.display()
            ),
        );
    };
    match std::fs::canonicalize(&starts) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => row(
            "Daemon",
            "Service unit",
            Status::Yellow,
            format!(
                "{} starts {}, which could not be examined ({err}); a match is unknown",
                unit.display(),
                starts.display()
            ),
        ),
        Err(_) => row(
            "Daemon",
            "Service unit",
            Status::Red,
            format!(
                "{} starts {}, which is missing. Fix: resolute setup systemd",
                unit.display(),
                starts.display()
            ),
        ),
        Ok(started) if started == this => {
            let name = unit.file_name().unwrap_or_default().to_string_lossy();
            let dropins = match unit_dropins(search, &name) {
                Ok(paths) => paths,
                Err(err) => return row("Daemon", "Service unit", Status::Yellow, format!("{} starts this binary; drop-ins could not be read ({err}), so tool namespace compatibility is unknown", unit.display())),
            };
            let mut files = vec![(unit.clone(), text)];
            for path in dropins {
                match std::fs::read_to_string(&path) {
                    Ok(text) => files.push((path, text)),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {},
                    Err(err) => return row("Daemon", "Service unit", Status::Yellow, format!("{} could not be read ({err}); tool namespace compatibility is unknown", path.display())),
                }
            }
            let needs_groups = files.iter().any(|(_, text)| unit_service_settings(text).iter().any(|(key, value)| key == "SystemCallFilter" && value.contains('@')));
            let groups = if needs_groups {
                let Some(text) = systemd_analysis(&["syscall-filter"]) else {
                    return row("Daemon", "Service unit", Status::Yellow, format!("{} uses system call groups whose definitions could not be read with systemd-analyze syscall-filter; tool namespace compatibility is unknown", unit.display()));
                };
                system_call_groups(&text)
            } else { Default::default() };
            let filters = unit_blocking_filters(&files, &groups);
            if filters.is_empty() {
                row("Daemon", "Service unit", Status::Green, format!("{} starts this binary; no unit filter blocks tool namespaces", unit.display()))
            } else {
                let settings = filters.iter().map(|(key, path)| format!("{key} in {}", path.display())).collect::<Vec<_>>().join(", ");
                let retained = files.iter().skip(1).any(|(_, text)| unit_service_settings(text).iter().any(|(key, value)|
                    !value.is_empty() && filters.iter().any(|(blocked, _)| blocked == key)
                        && (key != "RestrictSUIDSGID" || unit_boolean(value) == Some(true))));
                let repair = if retained || filters.iter().any(|(_, path)| path != &unit) {
                    let dropins = files.iter().skip(1).map(|(path, _)| path.display().to_string()).collect::<Vec<_>>().join(", ");
                    format!("Inspect with systemctl --user cat {name}; clear or override the blocking settings across the main unit and drop-ins ({dropins}), then systemctl --user daemon-reload and resolute daemon restart")
                } else { "Fix: resolute setup systemd".into() };
                row("Daemon", "Service unit", Status::Yellow, format!("{} starts this binary but {settings} blocks tool namespace setup. {repair}", unit.display()))
            }
        }

        Ok(_) => row(
            "Daemon",
            "Service unit",
            Status::Red,
            format!(
                "{} starts {}, not this binary ({}). Fix: resolute setup systemd",
                unit.display(),
                starts.display(),
                this.display()
            ),
        ),
    }
}

fn systemd_analysis(args: &[&str]) -> Option<String> {
    let mut command = std::process::Command::new("systemd-analyze");
    command.arg("--no-pager").args(args).env("SYSTEMD_COLORS", "0").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    for name in ["HOME", "XDG_CONFIG_HOME", "XDG_CONFIG_DIRS", "XDG_RUNTIME_DIR", "XDG_DATA_HOME", "XDG_DATA_DIRS", "SYSTEMD_UNIT_PATH"] {
        match std::env::var_os(name) {
            Some(value) => { command.env(name, value); }
            None => { command.env_remove(name); }
        }
    }
    let output = crate::sandbox::run::bounded_under(command, std::time::Duration::from_secs(5), crate::sandbox::run::Posture { sandboxed: false, waiver: crate::sandbox::run::Waiver::None }, &Default::default()).ok()?;
    (output.exit_code == Some(0) && !output.timed_out).then(|| String::from_utf8(output.stdout).ok()).flatten()
}

fn user_unit_paths(config_home: Option<&Path>) -> Vec<PathBuf> {
    if let Some(paths) = systemd_analysis(&["--user", "unit-paths"]) {
        let paths: Vec<_> = paths.lines().map(PathBuf::from).filter(|path| path.is_absolute()).collect();
        if !paths.is_empty() { return paths; }
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|path| path.is_absolute());
    let mut paths = Vec::new();
    if let Some(config) = config_home { paths.push(config.join("systemd/user.control")); }
    if let Some(runtime) = &runtime {
        for suffix in ["user.control", "transient", "generator.early"] { paths.push(runtime.join("systemd").join(suffix)); }
    }
    if let Some(config) = config_home { paths.push(config.join("systemd/user")); }
    for dir in std::env::split_paths(&std::env::var_os("XDG_CONFIG_DIRS").unwrap_or_else(|| "/etc/xdg".into())).filter(|dir| dir.is_absolute()) { paths.push(dir.join("systemd/user")); }
    paths.push("/etc/systemd/user".into());
    if let Some(runtime) = &runtime { paths.push(runtime.join("systemd/user")); }
    paths.push("/run/systemd/user".into());
    if let Some(runtime) = &runtime { paths.push(runtime.join("systemd/generator")); }
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|path| path.is_absolute()).or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    if let Some(data) = data { paths.push(data.join("systemd/user")); }
    for dir in std::env::split_paths(&std::env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into())).filter(|dir| dir.is_absolute()) { paths.push(dir.join("systemd/user")); }
    paths.extend(["/usr/local/lib/systemd/user".into(), "/usr/lib/systemd/user".into()]);
    if let Some(runtime) = runtime { paths.push(runtime.join("systemd/generator.late")); }
    if let Some(overrides) = std::env::var_os("SYSTEMD_UNIT_PATH") {
        let mut selected: Vec<_> = std::env::split_paths(&overrides).filter(|path| path.is_absolute()).collect();
        if overrides.to_string_lossy().ends_with(':') { selected.extend(paths); }
        return selected;
    }
    paths
}

fn unit_dropins(search: &[PathBuf], name: &str) -> std::io::Result<Vec<PathBuf>> {
    let mut directories = vec![format!("{name}.d")];
    if let Some(stem) = name.strip_suffix(".service") {
        for (at, _) in stem.match_indices('-').rev() { directories.push(format!("{}-.service.d", stem.get(..at).unwrap_or_default())); }
    }
    let places = search.iter().flat_map(|root| directories.iter().map(move |directory| root.join(directory)))
        .chain(search.iter().map(|root| root.join("service.d")));
    let mut files = std::collections::BTreeMap::new();
    for directory in places {
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.extension().is_some_and(|extension| extension == "conf") { files.entry(entry.file_name()).or_insert(path); }
        }
    }
    Ok(files.into_values().filter(|path| std::fs::canonicalize(path).ok().as_deref() != Some(Path::new("/dev/null"))).collect())
}

fn unit_service_settings(text: &str) -> Vec<(String, String)> {
    let mut service = false;
    let mut continued = String::new();
    let mut settings = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with(['#', ';']) { continue; }
        if let Some(part) = line.strip_suffix('\\') { continued.push_str(part); continued.push(' '); continue; }
        continued.push_str(line);
        let line = std::mem::take(&mut continued);
        let line = line.trim();
        if line.starts_with('[') { service = line == "[Service]"; continue; }
        if service && let Some((key, value)) = line.split_once('=') { settings.push((key.trim().into(), value.trim().into())); }
    }
    settings
}

fn unit_boolean(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

fn system_call_groups(text: &str) -> std::collections::BTreeMap<String, Vec<String>> {
    let mut groups = std::collections::BTreeMap::new();
    let mut group = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        if raw.starts_with('@') { group = line.into(); groups.entry(group.clone()).or_insert_with(Vec::new); }
        else if !group.is_empty() { groups.get_mut(&group).unwrap().push(line.into()); }
    }
    groups
}

fn syscall_group_contains(groups: &std::collections::BTreeMap<String, Vec<String>>, group: &str, call: &str, depth: usize) -> bool {
    depth < 64 && groups.get(group).is_some_and(|words| words.iter().any(|word| word == call || word.starts_with('@') && syscall_group_contains(groups, word, call, depth + 1)))
}

fn unit_blocking_filters(files: &[(PathBuf, String)], groups: &std::collections::BTreeMap<String, Vec<String>>) -> Vec<(String, PathBuf)> {
    const CALLS: [&str; 4] = ["openat2", "mount_setattr", "unshare", "mount"];
    const NAMESPACES: [&str; 5] = ["user", "mnt", "pid", "ipc", "net"];
    let mut suid = false;
    let mut namespaces = [true; 5];
    let mut namespaces_set = false;
    let mut calls = [true; 4];
    let mut call_mode = None;
    let mut netlink = true;
    let mut family_mode = None;
    let mut origins = std::collections::BTreeMap::new();
    for (path, text) in files {
        for (key, value) in unit_service_settings(text) {
            let before: Vec<bool> = match key.as_str() {
                "RestrictSUIDSGID" => vec![suid],
                "RestrictNamespaces" => namespaces.iter().map(|allowed| !allowed).collect(),
                "SystemCallFilter" => calls.iter().map(|allowed| !allowed).collect(),
                "RestrictAddressFamilies" => vec![!netlink],
                _ => continue,
            };
            let replaces = key == "RestrictSUIDSGID" || key == "RestrictNamespaces" && unit_boolean(&value).is_some() || value.is_empty() || key == "RestrictAddressFamilies" && value == "none";
            match key.as_str() {
                "RestrictSUIDSGID" => if let Some(active) = unit_boolean(&value) { suid = active; } else { continue; },
                "RestrictNamespaces" => {
                    if value.is_empty() { namespaces = [true; 5]; namespaces_set = false; }
                    else if let Some(active) = unit_boolean(&value) { namespaces = [!active; 5]; namespaces_set = true; }
                    else {
                        let deny = value.starts_with('~');
                        let words: Vec<_> = value.strip_prefix('~').unwrap_or(value.as_str()).split_whitespace().collect();
                        if words.iter().any(|word| !["user", "mnt", "pid", "ipc", "net", "uts", "cgroup", "time"].contains(word)) { continue; }
                        if !namespaces_set { namespaces = [deny; 5]; namespaces_set = true; }
                        for (at, name) in NAMESPACES.iter().enumerate() { if words.contains(name) { namespaces[at] = !deny; } }
                    }
                }
                "SystemCallFilter" => {
                    if value.is_empty() { calls = [true; 4]; call_mode = None; }
                    else {
                        let deny = value.starts_with('~');
                        if call_mode.is_none() { calls = [deny; 4]; call_mode = Some(deny); }
                        for word in value.strip_prefix('~').unwrap_or(value.as_str()).split_whitespace() {
                            let (word, errno) = word.split_once(':').map_or((word, None), |(word, errno)| (word, Some(errno)));
                            if !deny && errno.is_some() { continue; }
                            for (at, call) in CALLS.iter().enumerate() { if word == *call || word.starts_with('@') && syscall_group_contains(groups, word, call, 0) { calls[at] = !deny; } }
                        }
                    }
                }
                "RestrictAddressFamilies" => {
                    if value.is_empty() { netlink = true; family_mode = None; }
                    else if value == "none" { netlink = false; family_mode = None; }
                    else {
                        let deny = value.starts_with('~');
                        if family_mode.is_none() { netlink = deny; family_mode = Some(deny); }
                        if value.strip_prefix('~').unwrap_or(value.as_str()).split_whitespace().any(|word| word.trim_matches(['\'', '"']) == "AF_NETLINK") { netlink = !deny; }
                    }
                }
                _ => continue,
            }
            let after: Vec<bool> = match key.as_str() {
                "RestrictSUIDSGID" => vec![suid],
                "RestrictNamespaces" => namespaces.iter().map(|allowed| !allowed).collect(),
                "SystemCallFilter" => calls.iter().map(|allowed| !allowed).collect(),
                "RestrictAddressFamilies" => vec![!netlink],
                _ => unreachable!(),
            };
            for (at, blocked) in after.into_iter().enumerate() {
                let entry = (key.clone(), at);
                if !blocked { origins.remove(&entry); }
                else if replaces || !before[at] { origins.insert(entry, path.clone()); }
            }
        }
    }
    origins.into_iter().map(|((key, _), path)| (key, path)).collect::<std::collections::BTreeSet<_>>().into_iter().collect()
}

fn task_index(env: &Env) -> Result_ {
    let (held, derived) = match crate::cli::team_cmd::task_index_beside_the_logs(env.layout) {
        Ok(pair) => pair,
        Err(why) => return row("Tasks", "Task index", Status::Red, first_sentence(&why)),
    };
    let absent = derived
        .iter()
        .filter(|want| !held.iter().any(|have| have.task_id == want.task_id))
        .count();
    let differing = derived
        .iter()
        .filter(|want| {
            held.iter()
                .any(|have| have.task_id == want.task_id && have != *want)
        })
        .count();
    if absent == 0 && differing == 0 {
        return row(
            "Tasks",
            "Task index",
            Status::Green,
            format!(
                "{} task(s), in step with the session logs",
                held.len()
            ),
        );
    }
    row(
        "Tasks",
        "Task index",
        Status::Yellow,
        format!("{absent} absent, {differing} out of step"),
    )
}

fn first_sentence(text: &str) -> String {
    let line = text.lines().next().unwrap_or(text);
    match line.find(". ") {
        Some(at) => line[..=at].to_string(),
        None => line.to_string(),
    }
}

fn setup_walkthrough(env: &Env) -> Result_ {
    let (status, detail) = crate::setup::cadence::doctor_state(env.layout);
    row("Setup", "Walkthrough", status, detail)
}

fn file_triggers(env: &Env) -> Result_ {
    const NAME: &str = "File triggers";

    let project = crate::storage::ProjectLayout::for_project(env.project_root);
    if let Some(first) = crate::context::load::unreadable_skills(env.layout, Some(&project)).first() {
        return row(
            "Skills",
            NAME,
            Status::Yellow,
            format!("{first} File triggers unknown."),
        );
    }
    let installed = crate::context::load::skills(env.layout, Some(&project));
    let trust_of = crate::skills::install::trust_resolver(env.layout, Some(&project));

    let declared: Vec<&crate::skills::manifest::SkillManifest> = installed
        .iter()
        .filter(|skill| !skill.triggers.paths.is_empty())
        .collect();
    if declared.is_empty() {
        return row(
            "Skills",
            NAME,
            Status::Green,
            "no skill declares a file trigger",
        );
    }

    let inert: Vec<&str> = declared
        .iter()
        .filter(|skill| !skill.model_invocable || !trust_of(&skill.name).may_auto_load())
        .map(|skill| skill.name.as_str())
        .collect();
    if inert.is_empty() {
        return row(
            "Skills",
            NAME,
            Status::Green,
            format!("{} declared, all of them able to fire", declared.len()),
        );
    }
    row(
        "Skills",
        NAME,
        Status::Yellow,
        format!(
            "{} of {} declared triggers never fire ({}). Why: resolute skills list",
            inert.len(),
            declared.len(),
            inert.join(", ")
        ),
    )
}

fn contributions(env: &Env) -> Result_ {
    let problem = crate::cli::contribution_cmd::problem_faults(env.layout);
    if let Some(first) = problem.first() {
        return row(
            "Contributions",
            "Package format",
            Status::Red,
            if problem.len() == 1 {
                first.clone()
            } else {
                format!("{} contributions are not loaded. {first}", problem.len())
            },
        );
    }
    let incompatible = crate::cli::contribution_cmd::incompatible_notices(env.layout);
    if let Some(first) = incompatible.first() {
        return row(
            "Contributions",
            "Package format",
            Status::Yellow,
            first.clone(),
        );
    }
    row(
        "Contributions",
        "Package format",
        Status::Green,
        "all on resolute.toml",
    )
}

fn agents_load(env: &Env) -> Result_ {
    let listing = crate::agents::identity::listing(env.layout);
    let unread = listing.unread;
    match unread.first() {
        None if !listing.whole => row(
            "Contributions",
            "Agents load",
            Status::Red,
            format!(
                "{} could not be read whole; agent load state unknown",
                env.layout.agents().display()
            ),
        ),
        None => row(
            "Contributions",
            "Agents load",
            Status::Green,
            "every installed agent loads",
        ),
        Some(first) => row(
            "Contributions",
            "Agents load",
            Status::Red,
            match unread.len() {
                1 => format!(
                    "`{}` cannot be loaded (not messaged, scheduled or woken): {}",
                    first.name, first.why
                ),
                many => format!(
                    "{many} installed agents cannot be loaded (not messaged, scheduled or woken). `{}`: {}",
                    first.name, first.why
                ),
            },
        ),
    }
}

fn daemon_running(env: &Env) -> Result_ {
    match env.probe.daemon() {
        DaemonState::Up => match removed_under_the_daemon(env) {
            Some(gone) => row(
                "Daemon",
                "Process running",
                Status::Yellow,
                format!(
                    "running {gone}, which is no longer on disk (replaced or removed). Fix: resolute daemon stop, then resolute daemon start"
                ),
            ),
            None => match another_binary_than_this(the_daemons_binary(env), std::env::current_exe().ok().and_then(|exe| std::fs::canonicalize(exe).ok())) {
                Some(said) => row("Daemon", "Process running", Status::Yellow, said),
                None => match what_the_daemon_warns(env) {
                    warnings if warnings.is_empty() => row("Daemon", "Process running", Status::Green, "running"),
                    warnings => row("Daemon", "Process running", Status::Yellow, format!("running; warnings: {}", warnings.join(" "))),
                },
            },
        },
        DaemonState::Starting => row(
            "Daemon",
            "Process running",
            Status::Yellow,
            "a live pid with no socket yet",
        ),
        DaemonState::Down => {
            let waiting = crate::setup::systemd::waiting_unit(env.layout);
            if waiting.is_none() && crate::security::outbound::read_text_within(&env.layout.pid(), 32)
                .is_ok_and(|text| text.trim().parse::<u32>().is_ok()) {
                row("Daemon", "Process running", Status::Yellow, format!("not running; stale pidfile (previous daemon may have crashed). Start: resolute daemon start. Cause: {}", env.layout.daemon_log().display()))
            } else {
                down_row(waiting)
            }
        },
        DaemonState::CannotTell => row("Daemon", "Process running", Status::Yellow, CANNOT_TELL),
    }
}

fn what_the_daemon_warns(env: &Env) -> Vec<String> {
    crate::cli::client::Client::connect_if_running(&env.layout.socket())
        .ok()
        .flatten()
        .and_then(|client| client.ask_what_the_daemon_is_doing().ok())
        .and_then(|status| status.get("warnings").and_then(serde_json::Value::as_array).cloned())
        .into_iter()
        .flatten()
        .filter_map(|warning| warning.as_str().map(str::to_string))
        .collect()
}

fn shell() -> Result_ {
    match crate::tools::exec::the_shell_is_missing(std::env::var_os("PATH").as_deref()) {
        None => row("Sandbox", "Shell", Status::Green, "bash is on PATH"),
        Some(missing) => row("Sandbox", "Shell", Status::Red, missing),
    }
}

fn another_binary_than_this(running: Option<PathBuf>, this: Option<PathBuf>) -> Option<String> {
    let (running, this) = (running?, this?);
    (running != this).then(|| format!(
        "running {}, not this binary ({}), so the daemon may be a different build from this command. Apply: resolute daemon restart",
        running.display(),
        this.display()
    ))
}

fn the_daemons_binary(env: &Env) -> Option<PathBuf> {
    let pid = crate::daemon::pidfile::read_live_pid(&env.layout.pid())?;
    std::fs::canonicalize(format!("/proc/{pid}/exe")).ok()
}

fn removed_under_the_daemon(env: &Env) -> Option<String> {
    let pid = crate::daemon::pidfile::read_live_pid(&env.layout.pid())?;
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    exe.to_string_lossy().strip_suffix(" (deleted)").map(str::to_string)
}

fn config_valid(env: &Env) -> Result_ {
    match env.config {
        Ok(config) => {
            let warnings = config.warnings().count();
            if warnings == 0 {
                row("Daemon", "Config valid", Status::Green, "valid")
            } else {
                row(
                    "Daemon",
                    "Config valid",
                    Status::Yellow,
                    format!("{warnings} unknown or unusable key(s); defaults in use"),
                )
            }
        }
        Err(error) => {
            let fatals: Vec<&str> = error
                .diagnostics
                .fatals()
                .map(|fatal| fatal.message.as_str())
                .collect();
            row(
                "Daemon",
                "Config valid",
                Status::Red,
                match fatals.as_slice() {
                    [] => "the configuration was refused and said nothing".to_string(),
                    [only] => (*only).to_string(),
                    [first, rest @ ..] => format!(
                        "{} And {} more the loader found.",
                        first.trim_end_matches('.'),
                        rest.len()
                    ),
                },
            )
        }
    }
}

const GB: u64 = 1024 * 1024 * 1024;
const MB: u64 = 1024 * 1024;

fn bytes_under(path: &std::path::Path, unread: &mut Vec<String>) -> u64 {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return 0,
        Err(err) => {
            unread.push(format!("{}: {err}", path.display()));
            return 0;
        }
    };
    if !meta.is_dir() {
        return meta.len();
    }
    let listing = match std::fs::read_dir(path) {
        Ok(listing) => listing,
        Err(err) => {
            unread.push(format!("{}: {err}", path.display()));
            return 0;
        }
    };
    let mut total = 0;
    for entry in listing {
        match entry {
            Ok(entry) => total += bytes_under(&entry.path(), unread),
            Err(err) => unread.push(format!("{}: {err}", path.display())),
        }
    }
    total
}

pub fn size_words(bytes: u64) -> String {
    const KB: u64 = 1024;
    match bytes {
        b if b >= GB => format!("{:.1}GB", b as f64 / GB as f64),
        b if b >= MB => format!("{:.1}MB", b as f64 / MB as f64),
        b if b >= KB => format!("{:.1}KB", b as f64 / KB as f64),
        b => format!("{b}B"),
    }
}

fn cabinet_drawers(env: &Env) -> Result_ {
    match crate::context::cabinet::inspect_the_drawers(env.layout, crate::storage::perms::Policy::configured_for_operator()) {
        Ok((_, refused)) if !refused.is_empty() => row("Daemon", "File cabinet drawers", Status::Yellow, refused.join("; ")),
        Ok(_) => row("Daemon", "File cabinet drawers", Status::Green, "each follows its folder's full path".to_string()),
        Err(why) => row("Daemon", "File cabinet drawers", Status::Yellow, why.to_string()),
    }
}

fn stores_readable(env: &Env) -> Result_ {
    let roots = match env.config {
        Ok(config) => crate::storage::stores::Roots::resolve(env.layout, config),
        Err(_) => crate::storage::stores::Roots::under_home(env.layout),
    };
    let held_out: Vec<String> = crate::daemon::sessions_held_out(env.layout)
        .into_iter()
        .chain(crate::daemon::stores_that_do_not_read(&roots))
        .collect();
    match held_out.is_empty() {
        true => row("Daemon", "Stores readable", Status::Green, "every store readable by this binary"),
        false => row("Daemon", "Stores readable", Status::Yellow, held_out.join(" ")),
    }
}

fn disk_usage(env: &Env) -> Result_ {
    let layout = env.layout;
    let mut unread = Vec::new();
    let log_name = layout
        .daemon_log()
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let logs = std::fs::read_dir(layout.root())
        .map(|listing| {
            listing
                .filter_map(|entry| entry.ok())
                .filter(|entry| entry.file_name().to_string_lossy().starts_with(&log_name))
                .map(|entry| entry.path())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let parts: Vec<(&str, u64)> = vec![
        ("sessions", bytes_under(&layout.sessions(), &mut unread)),
        ("memory files", bytes_under(&layout.memory(), &mut unread)),
        ("prompt library", bytes_under(&layout.prompts(), &mut unread)),
        ("daemon logs", logs.iter().map(|log| bytes_under(log, &mut unread)).sum()),
        ("canary data", bytes_under(&layout.canaries(), &mut unread)),
        (
            "installed packages",
            [layout.skills(), layout.modes(), layout.agents(), layout.plugins()]
                .iter()
                .map(|dir| bytes_under(dir, &mut unread))
                .sum(),
        ),
    ];
    let total = bytes_under(layout.root(), &mut unread);
    let mut said = format!(
        "{} in {}: {}",
        size_words(total),
        layout.root().display(),
        parts
            .iter()
            .map(|(name, bytes)| format!("{name} {}", size_words(*bytes)))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let status = if unread.is_empty() {
        Status::Green
    } else {
        said.push_str(&format!(
            ". Not counted (unreadable): {}",
            unread.join("; ")
        ));
        if total == 0 { Status::Red } else { Status::Yellow }
    };
    row("Daemon", "Disk usage", status, said)
}

fn disk_space(env: &Env) -> Result_ {
    let Some(free) = env.survey.free_disk_bytes else {
        return row(
            "Daemon",
            "Disk space",
            Status::Yellow,
            format!(
                "free space at {} not known (minimum {}GB). Check the volume is mounted and readable, then run resolute doctor again.",
                env.layout.root().display(),
                crate::install::requirements::MINIMUM.disk_gb
            ),
        );
    };
    let human = format!(
        "{:.1}GB free at {}",
        free as f64 / GB as f64,
        env.layout.root().display()
    );
    if env.survey.disk_is_short() {
        return row(
            "Daemon",
            "Disk space",
            Status::Red,
            format!(
                "{human}, under the {}GB minimum. Fix: free space, or point `data_root` at a larger volume.",
                crate::install::requirements::MINIMUM.disk_gb
            ),
        );
    }
    let floor_mb = crate::daemon::space::floor_mb(env.config.ok());
    if floor_mb > 0 && free < floor_mb.saturating_mul(1024 * 1024) {
        return row(
            "Daemon",
            "Disk space",
            Status::Red,
            format!(
                "{human}, under the {floor_mb} MB `{}` floor. Fix: free space, or point `data_root` at a larger volume.",
                crate::daemon::space::DISK_FREE_FLOOR_KEY
            ),
        );
    }
    row("Daemon", "Disk space", Status::Green, human)
}

fn session_count(env: &Env) -> Result_ {
    let (rows, unread) = crate::cli::sessions_cmd::scan_and_unread(env.layout);
    let live = rows
        .into_iter()
        .filter(|r| !r.state.is_terminal() && r.state != crate::session::state::State::Detached)
        .count();
    let max = crate::daemon::sessions_that_fit_under(env.config.ok());
    let daemon = env.probe.daemon();
    let no_daemon = daemon == DaemonState::Down;
    let status = if live < max && unread.is_empty() {
        Status::Green
    } else if live <= max || no_daemon {
        Status::Yellow
    } else {
        Status::Red
    };
    let said = if live < max {
        format!("{live} active of {max}")
    } else if daemon == DaemonState::CannotTell && live > max {
        format!("{live} session(s) non-terminal in their logs; daemon state unknown. Why: resolute daemon status")
    } else if no_daemon && live > max {
        format!("{live} session(s) non-terminal in their logs, no daemon running (reconciled at daemon start)")
    } else {
        format!(
            "{live} active of {max}. List: `resolute sessions`. End one: `resolute end <id>`"
        )
    };
    let said = match crate::cli::sessions_cmd::not_counted(&unread) {
        Some(not_counted) => format!("{said}. {not_counted}"),
        None => said,
    };
    row("Daemon", "Session count", status, said)
}


#[cfg(test)]
mod landlock_answer_tests {
    #[test]
    fn landlock_is_said_to_hold_from_the_abi_the_sandbox_notice_confines_at() {
        for abi in [0, 1, 2, 3, 4, 6, 8] {
            let (said, holds) = super::landlock_answer(abi);
            let confines = crate::sandbox::landlock::isolation_notice(abi).contains("Landlock confines");
            assert_eq!(holds, confines, "the package step's Landlock answer and the sandbox notice disagree at ABI {abi}: {said}");
            assert!(said.starts_with(&format!("Landlock ABI {abi}:")), "the answer does not name the ABI it read: {said}");
            assert!(holds || said.contains("resolute doctor"), "an answer that Landlock does not hold names no way to learn what does: {said}");
        }
    }
}

#[cfg(test)]
mod folding {
    use super::*;

    fn a_long_row() -> Vec<Result_> {
        let check = CHECKS.first().expect("the build declares checks");
        vec![
            Result_ {
                check,
                status: Status::Yellow,
                current: "a sentence long enough that it cannot stand in a column of \
                          twenty-four characters, and long enough again that folding it \
                          has to happen more than once before it is done"
                    .into(),
            },
            Result_ {
                check,
                status: Status::Green,
                current: "short".into(),
            },
        ]
    }

    #[test]
    fn a_detail_too_long_for_its_column_is_folded_under_it() {
        let width = 100;
        let rendered = render_at(&a_long_row(), width);
        let rows: Vec<&str> = rendered.lines().collect();
        assert!(
            rows.len() > 3,
            "a detail that cannot fit its column was written on one line:\n{rendered}"
        );
        for line in rendered.lines() {
            assert!(
                line.chars().count() <= width,
                "a line runs past the width the table was given:\n{line}"
            );
        }
        for line in rows.iter().skip(1) {
            if line.starts_with(' ') {
                assert!(
                    line.starts_with(&" ".repeat(DETAIL_AT)) && !line.starts_with(&" ".repeat(DETAIL_AT + 1)),
                    "a folded line does not stand under the column it belongs to:\n{line}"
                );
            }
        }
    }

    #[test]
    fn no_row_runs_past_a_narrow_terminal() {
        let every = CHECKS
            .iter()
            .map(|check| Result_ {
                check,
                status: Status::Green,
                current: check.green.to_string(),
            })
            .chain(a_long_row())
            .collect::<Vec<_>>();
        for width in [NARROWEST, 4, 12, 20, 24, 30, 40, 53, 54, 60, 79, 80, 100] {
            let rendered = render_at(&every, width);
            assert!(
                rendered.lines().count() > every.len(),
                "a table of {} checks rendered {} lines at a terminal {width} wide, \
                 so this holds almost nothing to a width:\n{rendered}",
                every.len(),
                rendered.lines().count()
            );
            for line in rendered.lines() {
                assert!(
                    line.chars().count() <= width,
                    "a line of {} runs past a terminal {width} wide:\n{line}",
                    line.chars().count()
                );
            }
        }
    }

    #[test]
    fn a_narrow_row_still_says_the_name_the_status_and_what_was_expected() {
        let check = CHECKS.first().expect("the build declares checks");
        for width in [NARROWEST, 12, 24, 40] {
            let rendered = render_at(
                &[Result_ {
                    check,
                    status: Status::Red,
                    current: "a detail far too long for a narrow terminal to hold".into(),
                }],
                width,
            );
            let unbroken = |text: &str| -> String {
                text.chars().filter(|held| !held.is_whitespace()).collect()
            };
            let run_together = unbroken(&rendered);
            for wanted in [check.name, check.green, Status::Red.as_str(), "expected:"] {
                assert!(
                    run_together.contains(&unbroken(wanted)),
                    "folding a row to a terminal {width} wide dropped \
                     `{wanted}`:\n{rendered}"
                );
            }
        }
    }

    #[test]
    fn a_detail_that_fits_keeps_its_row_to_one_line() {
        let rendered = render_at(&a_long_row()[1..], 100);
        assert_eq!(
            rendered.lines().filter(|line| line.contains("short")).count(),
            1,
            "a detail that fits its column was folded:\n{rendered}"
        );
        assert!(
            !rendered.lines().any(|line| line.starts_with(' ')),
            "a row that fits carries a folded line:\n{rendered}"
        );
    }

    #[test]
    fn a_word_wider_than_the_column_is_broken_rather_than_left_to_run_over() {
        let check = CHECKS.first().expect("the build declares checks");
        let long = "/a/very/long/path/that/exceeds/the/column/width/by/a/wide/margin/\
                    resolute/settings.toml";
        let rendered = render_at(
            &[Result_ {
                check,
                status: Status::Green,
                current: long.into(),
            }],
            100,
        );
        for line in rendered.lines() {
            assert!(
                line.chars().count() <= 100,
                "a single word wider than its column runs past the table:\n{line}"
            );
        }
        let rejoined: String = rendered
            .lines()
            .filter(|line| line.starts_with(' '))
            .map(str::trim)
            .collect();
        assert_eq!(
            rejoined, long,
            "breaking a long word lost part of it:\n{rendered}"
        );
    }

    #[test]
    fn folding_keeps_every_word_and_breaks_only_between_them() {
        let said = "one two three four five six seven eight nine ten";
        let folded = folded(said, 11, 11);
        assert!(folded.len() > 1, "{folded:?}");
        assert_eq!(folded.join(" "), said, "folding lost or moved a word");
        for line in &folded {
            assert!(line.chars().count() <= 11, "a folded line is too wide: {line}");
        }
    }
}

fn seccomp_coverage_row(covered: &[&str], installs: bool) -> Result_ {
    let declared = crate::sandbox::policy::BLOCKED_SYSCALLS.len();
    if !installs {
        return row(
            "Sandbox",
            "Seccomp support",
            Status::Red,
            "available and configured, but a filter could NOT be installed in a test \
             process on this host. Every tool launch installs the same filter before \
             it runs and is refused when it does not install, so tool launches are \
             refused here. No setting fixes it - report it.",
        );
    }
    let missing: Vec<&str> = crate::sandbox::policy::BLOCKED_SYSCALLS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| !covered.contains(name))
        .collect();
    if missing.is_empty() {
        return row(
            "Sandbox",
            "Seccomp support",
            Status::Green,
            format!(
                "applied to every tool process; {declared} syscalls blocked: {}",
                crate::sandbox::policy::BLOCKED_SYSCALLS
                    .iter()
                    .map(|(name, _)| *name)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    row(
        "Sandbox",
        "Seccomp support",
        Status::Yellow,
        format!(
            "applied; {} of {declared} syscalls cannot be blocked on this architecture: {}. No setting fixes this; report it.",
            missing.len(),
            missing.join(", ")
        ),
    )
}

fn namespace_health(env: &Env) -> (Status, crate::sandbox::Degradation) {
    let operator_enabled = env
        .config
        .ok()
        .map(crate::sandbox::enabled_in_config)
        .unwrap_or(true);
    let degradation = crate::sandbox::Degradation::detect(&env.survey.kernel, operator_enabled);
    let status = match degradation.health() {
        Health::Green => Status::Green,
        Health::Yellow => Status::Yellow,
        Health::Red => Status::Red,
    };
    (status, degradation)
}

fn what_a_running_daemon_still_believes(env: &Env) -> &'static str {
    match env.probe.daemon() {
        DaemonState::Up => {
            " (Fresh-process view; the running daemon keeps its start-time view. After a kernel change: resolute daemon stop, then resolute daemon start.)"
        }
        _ => "",
    }
}

fn namespace_detail(degradation: crate::sandbox::Degradation, abi: u32) -> String {
    let evidence = if abi >= 3 {
        "Evidence additionally stacks Landlock write-file denial for session /tmp, the project and granted folders, including special files created after the scan."
    } else {
        "Evidence uses the bounded session /tmp scan without atomic special-file write denial because Landlock ABI 3 is unavailable. The host administrator must enable a kernel with Landlock ABI 3 or newer for that additional layer."
    };
    format!("{} {evidence}", degradation.namespaces_held())
}

fn sandbox(env: &Env) -> Vec<Result_> {
    let kernel = &env.survey.kernel;
    let (status, degradation) = namespace_health(env);

    let present: Vec<&str> = [
        ("user", kernel.user_namespaces),
        ("mount", kernel.mount_namespaces),
        ("network", kernel.network_namespaces),
        ("PID", kernel.pid_namespaces),
    ]
    .into_iter()
    .filter(|(_, have)| *have)
    .map(|(name, _)| name)
    .collect();
    let namespaces = match degradation {
        crate::sandbox::Degradation::Full => row(
            "Sandbox",
            "Namespace support",
            status,
            namespace_detail(degradation, crate::sandbox::landlock::abi()),
        ),
        crate::sandbox::Degradation::OperatorDisabled => row(
            "Sandbox",
            "Namespace support",
            status,
            "disabled by operator (`sandbox = false`)",
        ),
        _ if !present.is_empty() => row(
            "Sandbox",
            "Namespace support",
            status,
            format!(
                "{} - kernel lists {}. {} {} Threat model: SECURITY.md, `Filesystem escape`.{}",
                crate::sandbox::spawn::unavailable_reason()
                    .unwrap_or("the kernel lists them, but this process cannot enter one"),
                present.join(", "),
                crate::setup::isolation::isolation_doctor_line(false, crate::sandbox::landlock::abi()),
                crate::sandbox::spawn::apparmor_repair_when_degraded().unwrap_or_default(),
                what_a_running_daemon_still_believes(env),
            ),
        ),
        _ => row("Sandbox", "Namespace support", status, "none available"),
    };
    let namespaces = namespaces_known(namespaces, degradation, crate::install::requirements::namespaces_not_read());

    let seccomp = match (kernel.seccomp, degradation.filters_syscalls()) {
        (false, _) => row(
            "Sandbox",
            "Seccomp support",
            Status::Red,
            "unavailable; no syscall filtering",
        ),
        (true, true) => {
            seccomp_coverage_row(&crate::sandbox::seccomp::covered(), seccomp_installs())
        }
        (true, false) => row(
            "Sandbox",
            "Seccomp support",
            Status::Yellow,
            "available, NOT applied: sandbox = false. Fix: sandbox = true",
        ),
    };

    let user_ns = if crate::sandbox::spawn::Sandbox::available() {
        row("Sandbox", "User namespace", Status::Green, "available")
    } else {
        row(
            "Sandbox",
            "User namespace",
            status,
            crate::sandbox::spawn::unavailable_reason()
                .unwrap_or("unprivileged user namespaces are unavailable"),
        )
    };

    let (tool_cgroups, measured) = tool_cgroups(env);
    let cgroups = resource_limits(&tool_cgroups, &measured);

    let sandbox_on = env
        .config
        .ok()
        .map(crate::sandbox::enabled_in_config)
        .unwrap_or(true);
    let posture = crate::security::bridge::posture_for(sandbox_on);
    let egress = row(
        "Sandbox",
        "Network egress",
        if posture.enforces_egress() {
            Status::Green
        } else {
            Status::Yellow
        },
        match crate::sandbox::netns::last_namespace_outcome().outcome {
            crate::sandbox::netns::NamespaceOutcome::Failed(why) => {
                format!("{} Failure: {why}", posture.doctor_sentence())
            }
            _ => posture.doctor_sentence().to_string(),
        },
    );

    vec![
        namespaces,
        seccomp,
        user_ns,
        no_new_privs(sandbox_on),
        cgroups,
        tool_memory_ceiling(tool_cgroups, &measured),
        egress,
        plugin_confinement(env),
    ]
}

fn namespaces_known(measured: Result_, degradation: crate::sandbox::Degradation, unread: Option<String>) -> Result_ {
    match unread {
        Some(why) if !matches!(degradation, crate::sandbox::Degradation::Full | crate::sandbox::Degradation::OperatorDisabled) => row(
            "Sandbox",
            "Namespace support",
            Status::Yellow,
            format!("not known ({why})"),
        ),
        _ => measured,
    }
}

enum Measured {
    ByTheDaemon,
    InThisShell(String),
}

fn tool_cgroups(env: &Env) -> (crate::sandbox::cgroup::Status, Measured) {
    let state = env.probe.daemon();
    let answered = match state {
        DaemonState::Up => {
            let asked = crate::cli::client::Client::connect_if_running(&env.layout.socket())
                .and_then(|client| client.ok_or_else(|| "nothing answered on its socket".to_string()))
                .and_then(|client| client.ask_what_the_daemon_is_doing());
            match what_the_daemon_said_of_its_cgroup(asked) {
                Ok(said) => return (said, Measured::ByTheDaemon),
                Err(why) => Some(why),
            }
        }
        _ => None,
    };
    let uid = std::fs::metadata("/proc/self")
        .map(|me| std::os::unix::fs::MetadataExt::uid(&me).to_string())
        .unwrap_or_else(|_| "UID".into());
    let elsewhere = format!(
        "Tools run in the daemon's cgroup; under systemd that is user@{uid}.service, whose delegation can differ from this shell's."
    );
    let next = match (state, answered) {
        (DaemonState::Up, Some(why)) => why,
        (DaemonState::Down, _) => "No daemon to ask. Daemon view: resolute daemon start, then resolute doctor.".to_string(),
        _ => "Daemon not answering yet. Daemon view: resolute doctor once resolute daemon status says running.".to_string(),
    };
    (crate::sandbox::cgroup::status(), Measured::InThisShell(format!("{next} {elsewhere}")))
}

fn what_the_daemon_said_of_its_cgroup(asked: Result<serde_json::Value, String>) -> Result<crate::sandbox::cgroup::Status, String> {
    let status = asked.map_err(|why| format!(
        "The daemon did not answer ({why}). Daemon view: resolute doctor once resolute daemon status says running."
    ))?;
    match status.get("tool_cgroups") {
        None => Err("The daemon did not report its cgroup (older than this CLI). Fix: resolute daemon stop, resolute daemon start, then resolute doctor.".to_string()),
        Some(said) => crate::sandbox::cgroup::Status::from_report(said).ok_or_else(|| {
            "The daemon's cgroup report is in a form this CLI does not read (different releases). Fix: resolute daemon stop, resolute daemon start, then resolute doctor."
                .to_string()
        }),
    }
}

fn resource_limits(status: &crate::sandbox::cgroup::Status, measured: &Measured) -> Result_ {
    let (level, said) = match (status, measured) {
        (crate::sandbox::cgroup::Status::Full, Measured::ByTheDaemon) => {
            (Status::Green, "cpu, memory and pids ceilings enforced (cgroups v2)".to_string())
        }
        (crate::sandbox::cgroup::Status::Partial(missing), Measured::ByTheDaemon) => (
            Status::Yellow,
            format!("partial: no {} controller delegated; that ceiling not enforced", missing.join(" or ")),
        ),
        (crate::sandbox::cgroup::Status::Unavailable(why), Measured::ByTheDaemon) => (
            Status::Yellow,
            format!("not enforced ({why}); rlimits and the wall-time limit apply"),
        ),
        (crate::sandbox::cgroup::Status::Full, Measured::InThisShell(note)) => (
            Status::Green,
            format!("cpu, memory and pids delegated to this shell (cgroups v2); daemon not measured. {note}"),
        ),
        (crate::sandbox::cgroup::Status::Partial(missing), Measured::InThisShell(note)) => (
            Status::Yellow,
            format!(
                "partial for this shell (no {} controller); daemon not measured. {note}",
                missing.join(" or ")
            ),
        ),
        (crate::sandbox::cgroup::Status::Unavailable(why), Measured::InThisShell(note)) => (
            Status::Yellow,
            format!("not enforced for this shell ({why}); daemon not measured; rlimits and the wall-time limit apply. {note}"),
        ),
    };
    row("Sandbox", "Resource limits", level, said)
}

fn tool_memory_ceiling(status: crate::sandbox::cgroup::Status, measured: &Measured) -> Result_ {
    let why = match status {
        crate::sandbox::cgroup::Status::Full => None,
        crate::sandbox::cgroup::Status::Partial(missing) if !missing.contains(&"memory") => None,
        crate::sandbox::cgroup::Status::Partial(_) => Some("no memory controller is delegated"),
        crate::sandbox::cgroup::Status::Unavailable(why) => Some(why),
    };
    match (why, measured) {
        (None, Measured::ByTheDaemon) => row("Sandbox", "Tool memory cap", Status::Green,
            "memory controller delegated"),
        (Some(why), Measured::ByTheDaemon) => row("Sandbox", "Tool memory cap", Status::Yellow,
            format!("memory cap NOT enforced ({why}); tools can exceed their memory limit")),
        (None, Measured::InThisShell(note)) => row("Sandbox", "Tool memory cap", Status::Green,
            format!("memory controller delegated to this shell; daemon not measured. {note}")),
        (Some(why), Measured::InThisShell(note)) => row("Sandbox", "Tool memory cap", Status::Yellow,
            format!("memory cap NOT enforced for this shell ({why}); tools can exceed their memory limit if the daemon has the same. {note}")),
    }
}

fn seccomp_installs() -> bool {
    let filter = crate::sandbox::seccomp::filter_for(crate::sandbox::seccomp::Options::standard());
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return false;
    }
    if pid == 0 {
        let installed = crate::sandbox::set_no_new_privs().is_ok()
            && filter.install_here().is_ok()
            && crate::sandbox::seccomp::filter_installed();
        unsafe { libc::_exit(if installed { 0 } else { 1 }) }
    }
    crate::sandbox::exit_code_of(pid) == Some(0)
}

fn no_new_privs(sandbox_on: bool) -> Result_ {
    const NAME: &str = "No-new-privileges";

    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return row(
            "Sandbox",
            NAME,
            Status::Yellow,
            "not checked (fork failed)",
        );
    }
    if pid == 0 {
        let applied =
            crate::sandbox::set_no_new_privs().is_ok() && crate::sandbox::no_new_privs_set();
        unsafe { libc::_exit(if applied { 0 } else { 1 }) }
    }
    let set = crate::sandbox::exit_code_of(pid) == Some(0);

    if set && !sandbox_on {
        row(
            "Sandbox",
            NAME,
            Status::Yellow,
            "available, NOT applied: sandbox = false (tools can gain privileges via setuid). Fix: sandbox = true",
        )
    } else if set {
        row(
            "Sandbox",
            NAME,
            Status::Green,
            "set before exec on every tool process",
        )
    } else {
        row(
            "Sandbox",
            NAME,
            Status::Yellow,
            "NOT set: host refuses PR_SET_NO_NEW_PRIVS (tools can gain privileges via setuid; seccomp cannot install)",
        )
    }
}

fn plugin_confinement(env: &Env) -> Result_ {
    use crate::plugin::install::{Confinement, confinement_available, discover_or_refuse};
    use crate::plugin::manifest::FsAccess;
    use crate::sandbox::spawn::FsEnforcement;

    const NAME: &str = "Plugin confinement";

    let available = confinement_available();
    let found = match discover_or_refuse(env.layout, env.config.ok(), env!("CARGO_PKG_VERSION")) {
        Ok(found) => found,
        Err(why) => {
            return row(
                "Sandbox",
                NAME,
                Status::Yellow,
                format!("{why}. No plugin loads until it can be read."),
            );
        }
    };
    let declared: Vec<(Confinement, FsAccess)> =
        found
            .iter()
            .filter_map(|plugin| {
                plugin
                    .outcome
                    .as_ref()
                    .ok()
                    .map(|manifest| (plugin.confinement, manifest.permissions.filesystem))
            })
            .collect();

    if declared.is_empty() {
        return row(
            "Sandbox",
            NAME,
            Status::Green,
            "no plugins installed",
        );
    }

    let total = declared.len();
    let states: Vec<FsEnforcement> = declared
        .iter()
        .map(|(confinement, access)| {
            FsEnforcement::predicted(*confinement == Confinement::Confined, *access, available)
        })
        .collect();
    let count = |wanted: FsEnforcement| states.iter().filter(|s| **s == wanted).count();

    let unenforceable = count(FsEnforcement::UnavailableOnThisHost);
    if unenforceable > 0 {
        return row(
            "Sandbox",
            NAME,
            Status::Yellow,
            format!(
                "{unenforceable} of {total} confined plugins not started: host cannot enforce a filesystem scope ({})",
                crate::sandbox::spawn::unavailable_reason()
                    .unwrap_or("unprivileged user namespaces are unavailable")
            ),
        );
    }

    let unconfined = count(FsEnforcement::InstalledUnconfined);
    if unconfined > 0 {
        return row(
            "Sandbox",
            NAME,
            Status::Yellow,
            format!(
                "{unconfined} of {total} run unconfined (by choice)"
            ),
        );
    }

    let full = count(FsEnforcement::DeclaredFull);
    let enforced = states.iter().filter(|s| s.is_enforced()).count();
    if enforced + full != total {
        return row(
            "Sandbox",
            NAME,
            Status::Yellow,
            format!(
                "{} of {total} plugins are in an unknown confinement state, which should never happen. The operator reports it to security@freedomllm.ai with the output of `resolute doctor --json`, and runs `resolute plugins` to see which plugins they are.",
                total - enforced - full
            ),
        );
    }
    row(
        "Sandbox",
        NAME,
        Status::Green,
        if full == 0 {
            format!("{total} confined; filesystem scopes enforced (mount namespace)")
        } else {
            format!(
                "{total} confined ({full} declare `full`); declared scopes enforced"
            )
        },
    )
}

fn backend_endpoint(env: &Env) -> Option<(String, u16)> {
    the_backend_endpoint(env.config.ok()?)
}

pub(crate) fn the_model_service_reach(layout: &Layout, config: &Config) -> Reach {
    let endpoint = the_backend_endpoint(config);
    Host { layout, config: Some(config) }.takes_a_connection(endpoint.as_ref().map(|(host, port)| (host.as_str(), *port)))
}

fn the_backend_endpoint(config: &Config) -> Option<(String, u16)> {
    let text = |key: &str| config.get(key).and_then(|e| e.node.as_str().map(str::to_string)).filter(|held| !held.trim().is_empty());
    let url = text("model.base_url").or_else(|| {
        let backend = text("model.backend")?;
        crate::cli::providers::find_listed(Some(config), &backend)
            .map(|listed| listed.base_url.to_string())
            .filter(|url| !url.is_empty())
    })?;
    let scheme = url.split("://").next().unwrap_or_default().to_ascii_lowercase();
    let rest = url.split("://").nth(1).unwrap_or(&url);
    let authority = rest.split('/').next().unwrap_or(rest);
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => match port.parse::<u16>() {
            Ok(port) => (host, port),
            Err(_) => (authority, default_port(&scheme)),
        },
        None => (authority, default_port(&scheme)),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    (!host.is_empty()).then(|| (host.to_string(), port))
}

fn default_port(scheme: &str) -> u16 {
    if scheme == "http" {
        80
    } else {
        443
    }
}

fn backend_host(env: &Env) -> Option<String> {
    backend_endpoint(env).map(|(host, _)| host)
}

fn spoken(endpoint: &Option<(String, u16)>) -> String {
    match endpoint {
        Some((host, port)) => format!("{host}:{port}"),
        None => String::new(),
    }
}

const NOT_LOADED: &str = "configuration did not load;";

fn backend_reachable(env: &Env) -> Result_ {
    if env.config.is_err() {
        return row(
            "Model",
            "Backend reachable",
            Status::Yellow,
            format!("{NOT_LOADED} backend unknown. Why: resolute config check"),
        );
    }
    let endpoint = backend_endpoint(env);
    let asked = endpoint.as_ref().map(|(host, port)| (host.as_str(), *port));
    match env.probe.takes_a_connection(asked) {
        Reach::Reached => row(
            "Model",
            "Backend reachable",
            Status::Green,
            format!("{} takes a connection", spoken(&endpoint)),
        ),
        Reach::Slow => row(
            "Model",
            "Backend reachable",
            Status::Yellow,
            format!("{} is slow to take a connection", spoken(&endpoint)),
        ),
        Reach::Failed => row(
            "Model",
            "Backend reachable",
            Status::Red,
            format!("nothing answers at {}", spoken(&endpoint)),
        ),
        Reach::NothingToReach => row(
            "Model",
            "Backend reachable",
            Status::Yellow,
            "no backend configured",
        ),
    }
}

fn models_unread(env: &Env, problems: &[String]) -> Option<String> {
    problems.first().map(|first| {
        format!(
            "{} could not be read whole; installed models unknown: {first}",
            env.layout.models().display()
        )
    })
}

fn model_configured(env: &Env) -> Result_ {
    let (installed, problems) = crate::gateway::store::scan(&env.layout.models());
    if env.config.is_err() && installed.is_empty() {
        return row(
            "Model",
            "Model configured",
            Status::Yellow,
            "configuration could not be read; model unknown. Why: resolute config check",
        );
    }
    let declared = env
        .config
        .ok()
        .and_then(|c| c.get("model.id"))
        .and_then(|e| e.node.as_str().map(str::to_string))
        .filter(|s| !s.is_empty());
    match (installed.len(), declared) {
        (0, None) => match models_unread(env, &problems) {
            Some(said) => row("Model", "Model configured", Status::Red, said),
            None => row(
                "Model",
                "Model configured",
                Status::Red,
                "none. Set: resolute setup model",
            ),
        },
        (0, Some(id)) => match the_model_key_written_in_plain_text(env) {
            Some(file) => row(
                "Model",
                "Model configured",
                Status::Yellow,
                format!("`{id}`, from [model] in config; API key in plain text in {}. Move it to secrets.toml: resolute setup model (secrets file) or /model-config in a session", file.display()),
            ),
            None => match env.probe.models_ollama_lists() {
                Some(listed) if !ollama_lists(&listed, &id) => row(
                    "Model",
                    "Model configured",
                    Status::Red,
                    format!("`{id}`, from [model] in config, and Ollama on this machine does not list it, so a session cannot start on it. Fix: `ollama pull {id}`, or choose another: resolute setup model"),
                ),
                _ => row(
                    "Model",
                    "Model configured",
                    Status::Green,
                    format!("`{id}`, from [model] in config"),
                ),
            },
        },
        (n, _) => row(
            "Model",
            "Model configured",
            Status::Green,
            format!("{n} installed"),
        ),
    }
}

fn ollama_lists(listed: &[String], id: &str) -> bool {
    listed.iter().any(|name| name == id || (!id.contains(':') && *name == format!("{id}:latest")))
}

fn the_model_key_written_in_plain_text(env: &Env) -> Option<PathBuf> {
    let entry = env.config.ok()?.get("model.api_key")?;
    let written = entry.node.as_str().is_some_and(|key| !key.is_empty()) && entry.reference.is_none();
    written.then(|| entry.origin.file.clone()).flatten()
}

fn license_class(env: &Env) -> Result_ {
    let (installed, problems) = crate::gateway::store::scan(&env.layout.models());
    if installed.is_empty() {
        if let Some(said) = models_unread(env, &problems) {
            return row("Model", "License class", Status::Yellow, said);
        }
        let declared = env.config.ok().and_then(|c| {
            let id = c.get("model.id")?.node.as_str()?.to_string();
            let class = c
                .get("model.license_class")
                .and_then(|e| e.node.as_str().map(str::to_string));
            Some((id, class))
        });
        return match declared {
            None => row(
                "Model",
                "License class",
                Status::Green,
                "no model files installed, so no license class to check",
            ),
            Some((id, Some(class))) if crate::events::LicenseClass::parse(&class).is_some() => row(
                "Model",
                "License class",
                Status::Green,
                format!("`{class}` on the configured model `{id}`"),
            ),
            Some((id, _)) => row(
                "Model",
                "License class",
                Status::Yellow,
                format!(
                    "unassigned on `{id}`. Fix: `resolute config set model.license_class <class>` ({})",
                    license_classes()
                ),
            ),
        };
    }
    let unassigned: Vec<&crate::gateway::store::Entry> = installed
        .iter()
        .filter(|entry| crate::events::LicenseClass::parse(&entry.manifest.license_class).is_none())
        .collect();
    if unassigned.is_empty() {
        row(
            "Model",
            "License class",
            Status::Green,
            format!("assigned on all {}", installed.len()),
        )
    } else {
        row(
            "Model",
            "License class",
            Status::Yellow,
            format!(
                "unassigned on {} (fixed at add time). Fix, per model: {}. <class>: {}",
                unassigned.iter().map(|entry| entry.manifest.id.as_str()).collect::<Vec<_>>().join(", "),
                unassigned.iter().map(|entry| {
                    let manifest = &entry.manifest;
                    let word = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
                    let provider = crate::cli::providers::find_listed(env.config.ok(), &manifest.config_key)
                        .filter(|provider| provider.adapter.as_str() == manifest.backend)
                        .or_else(|| crate::cli::providers::find_listed(env.config.ok(), &manifest.backend));
                    let backend = provider.map(|provider| word(&provider.key)).unwrap_or_else(|| "<provider>".to_string());
                    let mut add = format!("resolute models add --backend {backend} --id {} --license-class <class> --config-key {} --name {} --window {} --instruction-tier {}", word(&manifest.id), word(&manifest.config_key), word(&manifest.name), manifest.window, manifest.instruction_tier.as_str());
                    if let Some(description) = &manifest.description { add.push_str(&format!(" --description {}", word(description))); }
                    let not_preserved = if manifest.fallback != crate::gateway::manifest::Fallback::default() || manifest.sampling.temperature.is_some() || manifest.sampling.max_tokens.is_some() || manifest.sampling.top_p.is_some() {
                        " Its fallback and sampling settings are not preserved: record them first and restore them after."
                    } else { "" };
                    format!("`resolute models remove {}` then `{add}`{not_preserved}", word(&manifest.id))
                }).collect::<Vec<_>>().join("; "),
                license_classes()
            ),
        )
    }
}

fn license_classes() -> String {
    use crate::events::LicenseClass;
    [
        LicenseClass::Own,
        LicenseClass::PermissiveReviewed,
        LicenseClass::Restricted,
        LicenseClass::Proprietary,
    ]
    .map(|class| format!("`{}`", class.as_str()))
    .join(", ")
}

fn data_dir_writable(env: &Env) -> Result_ {
    let root = env.layout.root();
    let probe = root.join(format!(".doctor-write-probe-{}-{:016x}", std::process::id(), u64::from_le_bytes(crate::session::live::entropy()[..8].try_into().unwrap_or_default())));
    let made = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&probe).map(drop)
    };
    match made {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            row(
                "Memory",
                "Data dir writable",
                Status::Green,
                format!("writable at {}", root.display()),
            )
        }
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => row(
            "Memory",
            "Data dir writable",
            Status::Red,
            format!("read-only at {} (sessions, memory and logs cannot be written). Fix: give this account write access, or point `data_root` at a writable directory", root.display()),
        ),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => row(
            "Memory",
            "Data dir writable",
            Status::Yellow,
            format!(
                "{} not created yet (the daemon creates it)",
                root.display()
            ),
        ),
        Err(err) => row(
            "Memory",
            "Data dir writable",
            Status::Red,
            format!("{}: {err}", root.display()),
        ),
    }
}

fn memory_index(env: &Env) -> Result_ {
    if let Err(why) = crate::memory::check_project_location(env.layout, &env.project_root.display().to_string()) { return row("Memory", "MEMORY.md index", Status::Red, why); }
    let project = env.project_root.display().to_string();
    let path = crate::memory::index_path(env.layout, &project);
    match std::fs::read_to_string(&path) {
        Ok(_) => row(
            "Memory",
            "MEMORY.md index",
            Status::Green,
            format!("readable at {}", path.display()),
        ),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => row(
            "Memory",
            "MEMORY.md index",
            Status::Green,
            "not written yet for this project",
        ),
        Err(err) if err.kind() == std::io::ErrorKind::InvalidData => row(
            "Memory",
            "MEMORY.md index",
            Status::Red,
            format!(
                "{} is not a readable index ({err}). Fix: remove the bytes that are not text, or move it aside, then run doctor again",
                path.display()
            ),
        ),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => row(
            "Memory",
            "MEMORY.md index",
            Status::Red,
            format!(
                "{}: this account cannot read it ({err}). Fix: its owner or an administrator grants read and write access, then run doctor again",
                path.display()
            ),
        ),
        Err(err) => row(
            "Memory",
            "MEMORY.md index",
            Status::Red,
            format!(
                "{} could not be read ({err}). Fix: repair what the error names, or move it aside, then run doctor again",
                path.display()
            ),
        ),
    }
}

fn the_classifier_cache(env: &Env) -> Result_ {
    let path = crate::sandbox::classifier::Cache::path(env.layout, env.project_root);
    let unusable = |what: &str, err: std::io::Error| {
        row(
            "Sandbox",
            "Classifier cache",
            Status::Red,
            format!(
                "{} {what} ({err}); answers not cached. Fix: resolute cache clear",
                path.display()
            ),
        )
    };
    match std::fs::read_to_string(&path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            row("Sandbox", "Classifier cache", Status::Green, "not written yet for this project")
        }
        Err(err) => unusable("cannot be read", err),
        Ok(_) => match std::fs::OpenOptions::new().append(true).open(&path) {
            Ok(_) => row("Sandbox", "Classifier cache", Status::Green, format!("readable and writable at {}", path.display())),
            Err(err) => unusable("cannot be written", err),
        },
    }
}

fn dashboard_bind(env: &Env) -> String {
    crate::daemon::dashboard::settings_from(env.config.as_ref().ok().copied()).bind
}

fn dashboard_port(env: &Env) -> u16 {
    crate::daemon::dashboard::settings_from(env.config.as_ref().ok().copied())
        .remembered_port
        .filter(|port| *port != 0)
        .unwrap_or(crate::daemon::dashboard::PREFERRED_PORT)
}

fn dashboard_home_address(bind: &str, detected: Option<Result<crate::daemon::home_address::Found, String>>) -> Result_ {
    match detected {
        None => row("Network", "Dashboard home address", Status::Green, format!("not asked for (dashboard.bind = {bind})")),
        Some(Ok(found)) => row("Network", "Dashboard home address", Status::Green, format!("{} ({}); used from the next daemon start", found.address, found.interface)),
        Some(Err(why)) => row("Network", "Dashboard home address", Status::Yellow, crate::daemon::home_address::not_found_sentence(&why)),
    }
}

fn dashboard_firewall(bind: &str, port: u16, judge: &dyn Fn(u16) -> crate::setup::firewall::Firewall) -> Result_ {
    use crate::setup::firewall::Firewall;
    if crate::daemon::dashboard::bind_is_loopback(bind) {
        return row("Network", "Dashboard firewall", Status::Green, "this machine only; no firewall applies");
    }
    let found = judge(port);
    let status = match found {
        Firewall::NoneActive | Firewall::Allows(_) => Status::Green,
        Firewall::Drops { .. } | Firewall::CannotTell { .. } => Status::Yellow,
    };
    row("Network", "Dashboard firewall", status, crate::setup::firewall::firewall_sentence(&found, port))
}

fn system_resolves_from(host: &str, run: &dyn Fn(&Path, &str) -> Option<Vec<u8>>) -> bool {
    ["/usr/bin/getent", "/bin/getent"].into_iter().any(|program| {
        run(Path::new(program), host).is_some_and(|bytes| {
            String::from_utf8_lossy(&bytes).lines().any(|line| {
                line.split_whitespace().next().is_some_and(|address| address.parse::<std::net::IpAddr>().is_ok())
            })
        })
    })
}

fn dns(env: &Env) -> Result_ {
    if env.config.is_err() {
        return row(
            "Network",
            "DNS resolution",
            Status::Yellow,
            format!("{NOT_LOADED} hostname unknown. Why: resolute config check"),
        );
    }
    let host = backend_host(env);
    match env.probe.resolve(host.as_deref()) {
        Reach::Reached => row(
            "Network",
            "DNS resolution",
            Status::Green,
            format!("{} resolves", host.unwrap_or_default()),
        ),
        Reach::Slow => row(
            "Network",
            "DNS resolution",
            Status::Yellow,
            format!("{} resolves slowly", host.unwrap_or_default()),
        ),
        Reach::Failed => row(
            "Network",
            "DNS resolution",
            Status::Red,
            match host.as_deref() {
                Some(host) if env.probe.system_resolves(host) => format!("{host} resolves for the system through NSS but not for Resolute (the static musl build reads /etc/hosts and DNS only; NSS modules and split DNS can answer differently). The operator should use the address or add it to /etc/hosts."),
                _ => format!("{} does not resolve", host.unwrap_or_default()),
            },
        ),
        Reach::NothingToReach => row(
            "Network",
            "DNS resolution",
            Status::Yellow,
            "no hostname configured to resolve",
        ),
    }
}

fn signing_keys(env: &Env) -> Result_ {
    if let Err(why) = crate::security::signing::active_keys(&crate::security::signing::embedded_key()) {
        return row("Contributions", "Signing keys", Status::Red, why);
    }
    let embedded = matches!(
        crate::security::signing::embedded_key(),
        crate::security::signing::PublicKey::Embedded(_) | crate::security::signing::PublicKey::Ring { .. }
    );
    let (stopped, keys) = crate::skills::install::Keys::at(env.layout.root()).keys_and_what_stopped_the_read();
    if let Some(why) = stopped {
        return row(
            "Contributions",
            "Signing keys",
            Status::Yellow,
            format!(
                "{}; publisher keys could not be read (their packages verify as unverified): {why}",
                if embedded { "Freedom LLM key embedded" } else { "no Freedom LLM key in this build" }
            ),
        );
    }
    let added = keys.len();
    let detail = match (embedded, added) {
        (true, 0) => "Freedom LLM key embedded; no publisher keys added".to_string(),
        (true, n) => format!("Freedom LLM key embedded; {n} publisher key(s) added"),
        (false, 0) => "no Freedom LLM key in this build, no publisher keys; everything verifies as unverified"
            .to_string(),
        (false, n) => format!(
            "no Freedom LLM key in this build; {n} publisher key(s); nothing core-verified"
        ),
    };
    row(
        "Contributions",
        "Signing keys",
        if embedded {
            Status::Green
        } else {
            Status::Yellow
        },
        detail,
    )
}

fn platform_bots(env: &Env) -> Result_ {
    let configured = |key: &str| {
        env.config
            .ok()
            .and_then(|c| c.get(key))
            .and_then(|entry| entry.node.as_str().map(str::to_string))
            .is_some_and(|value| !value.is_empty())
    };
    let credentials = [
        ("telegram", configured("platforms.telegram.token")),
        ("discord", configured("platforms.discord.token")),
        (
            "slack",
            configured("platforms.slack.token") && configured("platforms.slack.app_token"),
        ),
    ];

    let listing = crate::agents::identity::listing(env.layout);
    if !listing.whole {
        return row(
            "Platform",
            "Bot connections",
            Status::Yellow,
            format!(
                "{} could not be read whole; platform channels unknown",
                env.layout.agents().display()
            ),
        );
    }
    if crate::daemon::platforms::the_own_agent_answers(env.config.ok()) {
        return the_own_agents_bots(env, &credentials, &listing.agents);
    }
    let agents = listing.agents;
    let fallback = crate::daemon::platforms::answers_messages(env.config.ok()).filter(|named| agents.iter().any(|agent| &agent.name == named));
    let mut connected: Vec<String> = Vec::new();
    let mut waiting: Vec<String> = Vec::new();
    let mut unanswered: Vec<&str> = Vec::new();
    for (platform, has_credentials) in credentials {
        let declared = agents
            .iter()
            .filter(|agent| agent.platforms.identity(platform).is_some())
            .count();
        if declared == 0 && fallback.is_none() {
            if has_credentials && !crate::daemon::platforms::delivers_reminders(env.config.ok(), platform) {
                unanswered.push(platform);
            }
            continue;
        }
        if declared == 0 && !has_credentials {
            continue;
        }
        let entry = match (declared, &fallback) {
            (0, Some(named)) => format!("{platform} (answered by `{named}`, agent_runtime.answers_messages)"),
            _ => format!("{platform} ({declared} agent(s))"),
        };
        if has_credentials {
            connected.push(entry);
        } else {
            waiting.push(entry);
        }
    }

    if !waiting.is_empty() {
        return row(
            "Platform",
            "Bot connections",
            Status::Yellow,
            format!(
                "{} declared, no token in [platforms.<platform>]: not connected{}",
                waiting.join(", "),
                if connected.is_empty() {
                    String::new()
                } else {
                    format!("; {} configured", connected.join(", "))
                }
            ),
        );
    }
    if !unanswered.is_empty() {
        return row(
            "Platform",
            "Bot connections",
            Status::Yellow,
            crate::daemon::platforms::nobody_answers(&unanswered.join(", "), env.config.ok()),
        );
    }
    if connected.is_empty() {
        return row(
            "Platform",
            "Bot connections",
            Status::Green,
            "no agent declares a platform channel",
        );
    }
    let (_, reach) = chat_reach(env);
    if let Some(unhealthy) = bot_health(env, |agent| match agent == crate::daemon::platforms::THE_OWN_AGENT {
        true => None,
        false => Some(format!("`{agent}`")),
    }) {
        return unhealthy;
    }
    row(
        "Platform",
        "Bot connections",
        Status::Yellow,
        format!(
            "{} configured (live state: running daemon only). {reach} {}",
            connected.join(", "),
            person_notice(env)
        ),
    )
}

fn chat_reach(env: &Env) -> (Vec<String>, String) {
    let allowed: Vec<String> = env
        .config
        .ok()
        .and_then(|c| c.get("platforms.allowed_chat_ids"))
        .and_then(|entry| entry.node.as_array())
        .map(|nodes| {
            nodes
                .iter()
                .filter_map(|node| node.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let reach = match crate::agents::connector::activation_warning(&allowed) {
        Some(warning) => warning.to_string(),
        None => format!(
            "{} conversation(s) reach the agent.",
            allowed.len()
        ),
    };
    (allowed, reach)
}

fn person_notice(env: &Env) -> &'static str {
    let people = env.config.ok().and_then(|c| c.get("platforms.allowed_user_ids")).and_then(|entry| entry.node.as_array()).is_some_and(|users| !users.is_empty());
    if people { "The configured person list also restricts senders. Group permission approval is disabled by default." } else { crate::agents::connector::PERSON_ALLOWLIST_WARNING }
}

fn bot_health(env: &Env, shown: impl Fn(&str) -> Option<String>) -> Option<Result_> {
    let reading = match crate::agents::index::load(env.layout) {
        Ok(reading) => reading,
        Err(why) => return Some(row("Platform", "Bot connections", Status::Red, format!("The agent index at {} could not be read: {why}.", crate::agents::index::path(env.layout).display()))),
    };
    if !reading.unread.is_empty() {
        return Some(row("Platform", "Bot connections", Status::Red, format!("The agent index at {} is unreadable: {}. Bot health unknown. Fix: repair the index.", crate::agents::index::path(env.layout).display(), reading.unread.join("; "))));
    }
    let down: Vec<String> = reading.records
        .iter()
        .flat_map(|record| {
            let named = shown(&record.agent);
            record
                .platforms
                .iter()
                .filter(|(_, health)| health.starts_with("down:"))
                .filter_map(|(platform, health)| named.as_ref().map(|named| format!("{named} on {platform} is {health}")))
                .collect::<Vec<_>>()
        })
        .collect();
    if down.is_empty() {
        return None;
    }
    Some(match env.probe.daemon() {
        DaemonState::Up => row("Platform", "Bot connections", Status::Red, down.join("; ")),
        _ => row("Platform", "Bot connections", Status::Yellow, format!("last known: {} (live state: running daemon only)", down.join("; "))),
    })
}

fn the_own_agents_bots(env: &Env, credentials: &[(&str, bool)], agents: &[crate::agents::identity::Agent]) -> Result_ {
    let cfg = env.config.ok();
    let name = crate::daemon::platforms::the_own_agents_name(cfg);
    let declaring: Vec<String> = agents.iter().filter(|agent| ["telegram", "discord", "slack"].iter().any(|platform| agent.platforms.identity(platform).is_some())).map(|agent| format!("`{}`", agent.name)).collect();
    let mut unused = String::new();
    if crate::daemon::platforms::answers_messages(cfg).is_some() {
        unused.push_str(" `agent_runtime.answers_messages` is set and is not used until `agent_runtime.multi_agent` is on.");
    }
    if !declaring.is_empty() {
        unused.push_str(&format!(" {} declare(s) a chat bot in a manifest, which is not used until `agent_runtime.multi_agent` is on.", declaring.join(", ")));
    }
    let tokens: Vec<&str> = credentials.iter().filter(|(_, has)| *has).map(|(platform, _)| *platform).collect();
    if tokens.is_empty() {
        return row(
            "Platform",
            "Bot connections",
            Status::Green,
            format!("no chat platform has a token; {name} (the install's own agent) answers each one given a token.{unused}"),
        );
    }
    if let Some(unhealthy) = bot_health(env, |agent| match agent == crate::daemon::platforms::THE_OWN_AGENT {
        true => Some(format!("{name} (the install's own agent)")),
        false => Some(format!("`{agent}`")),
    }) {
        return unhealthy;
    }
    let (allowed, reach) = chat_reach(env);
    let answered: Vec<String> = tokens.iter().map(|platform| format!("{platform}: answered by {name} (the install's own agent)")).collect();
    let memory = match crate::agents::connector::PlatformPolicy::from_config(cfg).group_chats_read_memory {
        true => format!("{} `{}` is on, so a group chat reads everything a private chat reads: the shared memory, files your standing grants allow, your MCP server tools and, where the sandbox is off, an unconfined shell.", crate::agents::connector::PRIVATE_CHATS_READ_MEMORY, crate::agents::connector::GROUP_CHATS_READ_MEMORY),
        false => crate::agents::connector::PRIVATE_CHATS_READ_MEMORY.to_string(),
    };
    let limits = crate::daemon::platforms::the_chat_limits(cfg);
    let memory = match (&env.config, limits.declared()) {
        (Err(_), _) => format!("{memory} {}", crate::daemon::platforms::CHAT_CAP_UNREADABLE),
        (Ok(_), true) => memory,
        (Ok(_), false) => format!("{memory} {}", crate::daemon::platforms::CHAT_HAS_NO_SPENDING_CAP),
    };
    let memory = match crate::daemon::platforms::the_own_agent_answers_chat(env.layout) {
        true => memory,
        false => format!("{memory} Answering chat is turned off (`resolute agent resume {}` or Answer chat in Settings turns it on).", crate::daemon::platforms::THE_OWN_AGENT_BY_WORD),
    };
    row(
        "Platform",
        "Bot connections",
        if allowed.is_empty() { Status::Yellow } else { Status::Green },
        format!("{}. {reach} {memory} {}{unused}", answered.join("; "), person_notice(env)),
    )
}

fn mcp_network_admission(env: &Env) -> Result_ {
    let config = match env.config { Ok(config) => config, Err(_) => return row("MCP", "Network admission", Status::Red, format!("The owner configuration cannot be read. {}", crate::mcp::admission::MANUAL)) };
    let settings = crate::mcp::provider::Settings::from_config(config, env.layout);
    if let Some(why) = crate::mcp::tokens::Store::load(crate::mcp::tokens::store_path(env.layout)).why_unreadable() {
        return row("MCP", "Network admission", Status::Red, format!("The issued-token policy cannot be read: {why}. Restore its current address and device-key policy or issue a replacement token. {}", crate::mcp::admission::MANUAL));
    }
    let admission = crate::mcp::admission::Admission::load(env.layout.root());
    if let Err(why) = admission.capacity(settings.slots) { return row("MCP", "Network admission", Status::Red, why); }
    if config.get("mcp_server.allow_plain").and_then(|entry| entry.node.as_bool()).unwrap_or(false) && !admission.plain_consent() {
        return row("MCP", "Network admission", Status::Red, format!("Plain connections are requested but the owner's warning consent is absent; plain access remains off. {}", crate::mcp::admission::MANUAL));
    }
    if let Err(why) = crate::mcp::network::transport(&settings) { return row("MCP", "Network admission", Status::Red, why); }
    if settings.network_enabled {
        row("MCP", "Network admission", Status::Yellow, format!("Network access is configured; plain connections are {}. Remote device reach is not measured here. {}", if settings.allow_plain {"approved"} else {"off"}, crate::mcp::admission::MANUAL))
    } else { row("MCP", "Network admission", Status::Yellow, format!("Network access is off; local clients remain available. {}", crate::mcp::admission::MANUAL)) }
}

fn dashboard_https(env: &Env) -> Result_ {
    let Ok(config) = env.config else {
        return row("Dashboard", "HTTPS", Status::Yellow, "configuration unreadable; HTTPS unknown. Why: resolute config check");
    };
    let settings = crate::daemon::dashboard::settings_from(Some(config));
    if !settings.enabled {
        return row("Dashboard", "HTTPS", Status::Green, "dashboard off (dashboard.enabled = false)");
    }
    let home = env.layout.root();
    match crate::daemon::dashboard_tls::speaks_tls(&settings.bind, settings.tls, settings.plain_http_on_the_network) {
        Err(why) => row("Dashboard", "HTTPS", Status::Red, why),
        Ok(false) if crate::daemon::dashboard::bind_is_loopback(&settings.bind) => row("Dashboard", "HTTPS", Status::Green, format!("plain HTTP on {} only (this machine)", settings.bind)),
        Ok(false) => row("Dashboard", "HTTPS", Status::Yellow, crate::daemon::dashboard_tls::plain_on_the_network_notice(&settings.bind)),
        Ok(true) => match crate::daemon::dashboard_tls::key_file_problem(home) {
            Some(why) => row("Dashboard", "HTTPS", Status::Red, format!(
                "TLS key unusable; dashboard not served: {why}. Fix: `chmod 600 {}`, or remove {} and {} for a new pair, then resolute daemon restart.",
                crate::daemon::dashboard_tls::key_path(home).display(),
                crate::daemon::dashboard_tls::key_path(home).display(),
                crate::daemon::dashboard_tls::certificate_path(home).display()
            )),
            None => match crate::daemon::dashboard_tls::fingerprint_on_disk(home) {
                Some(fingerprint) => row("Dashboard", "HTTPS", Status::Green, format!("HTTPS on {}, self-signed, SHA-256 {fingerprint}", settings.bind)),
                None => row("Dashboard", "HTTPS", Status::Green, format!("HTTPS on {}; certificate made at next daemon start", settings.bind)),
            },
        },
    }
}

fn mcp(env: &Env) -> Result_ {
    if env.config.is_err() {
        return row(
            "MCP",
            "Connected servers",
            Status::Yellow,
            format!("{NOT_LOADED} servers unknown. Why: resolute config check"),
        );
    }
    let (configured, answered) = env.probe.mcp();
    if configured == 0 {
        return row("MCP", "Connected servers", Status::Green, "none configured".to_string());
    }
    let status = if answered == configured {
        Status::Green
    } else {
        Status::Yellow
    };
    row(
        "MCP",
        "Connected servers",
        status,
        format!(
            "{answered} of {configured} answered a test start (each session starts its own)"
        ),
    )
}

fn prompt_policy(env: &Env) -> Result_ {
    let config = match env.config {
        Ok(config) => config,
        Err(_) => {
            return row(
                "MCP",
                "Prompt policy",
                Status::Yellow,
                "configuration unreadable; prompt policy unknown",
            );
        }
    };
    let never = crate::mcp::stdio::Registry::never_prompting_in_config(config);
    if never.is_empty() {
        return row(
            "MCP",
            "Prompt policy",
            Status::Green,
            "every server prompts before its tools run",
        );
    }
    row(
        "MCP",
        "Prompt policy",
        Status::Yellow,
        format!("{} never prompt(s): {}", never.len(), never.join(", ")),
    )
}

pub fn process_argument_faults(config: &Config) -> Vec<String> {
    let redactor = crate::sandbox::redaction::from_config(Some(config));
    let mut faults = Vec::new();
    if let Some(entry) = config.get("mcp.servers")
        && let crate::config::value::Node::Table(servers) = &entry.node
    {
        for (name, entry) in servers {
            let crate::config::value::Node::Table(fields) = &entry.node else { continue; };
            let transport = fields.get("transport").and_then(|entry| entry.node.as_str()).map(crate::mcp::Transport::parse).unwrap_or(Some(crate::mcp::Transport::Stdio));
            if transport != Some(crate::mcp::Transport::Stdio) { continue; }
            let launched_in = crate::sandbox::policy::configured_process_directory(fields.get("working_directory").and_then(|entry| entry.node.as_str())).ok();
            if let Some(crate::config::value::Node::Array(args)) = fields.get("args").map(|entry| &entry.node)
                && args.iter().filter_map(|arg| arg.as_str()).any(|arg| redactor.argument_secret_in(arg, launched_in.as_deref()).is_some())
            {
                faults.push(format!("MCP server `{name}` will be refused because its startup args contain a credential in public process arguments. The operator must remove the credential from args and provide it in the server's declared env block instead."));
            }
        }
    }
    if let Some(entry) = config.get("hooks.custom")
        && let crate::config::value::Node::Table(hooks) = &entry.node
    {
        let launched_in = crate::sandbox::policy::configured_process_directory(config.get("hooks.working_directory").and_then(|entry| entry.node.as_str())).ok();
        for (name, entry) in hooks {
            let crate::config::value::Node::Table(fields) = &entry.node else { continue; };
            if let Some(command) = fields.get("command").and_then(|entry| entry.node.as_str())
                && redactor.argument_secret_in(command, launched_in.as_deref()).is_some()
            {
                faults.push(format!("Hook `{name}` will be refused because its command contains a credential in public process arguments. The operator must remove the credential from the command and provide an approved private credential file for the hook instead."));
            }
        }
    }
    faults.into_iter().map(|fault| redactor.redact(&fault).0).collect()
}

pub(crate) fn a_folder_holding_resolute_data(folder: &Path) -> bool {
    crate::sandbox::spawn::would_show_resolute_home(folder)
}

pub(crate) fn hook_scripts_a_session_project_exposes(config: &Config, project: &Path) -> Vec<String> {
    if a_folder_holding_resolute_data(project) { return Vec::new(); }
    scripts_agents_can_write(config, &[project.to_path_buf()]).into_iter().filter(|said| said.starts_with("hook `")).collect()
}

fn operator_named_paths(config: &Config, writable: &[PathBuf]) -> Vec<(String, PathBuf)> {
    use crate::config::value::Node;
    let writable: Vec<PathBuf> = writable.iter().filter_map(|folder| folder.canonicalize().ok()).collect();
    let in_a_writable_folder = |path: &Path| writable.iter().any(|folder| path.starts_with(folder));
    let inside = |words: &[String], launched_in: Option<&Path>| -> Vec<PathBuf> {
        words.iter().flat_map(|word| word.split_whitespace()).flat_map(|word| [Some(word), word.split_once('=').map(|(_, value)| value)]).flatten()
            .filter(|word| !word.is_empty() && !word.starts_with('-'))
            .filter_map(|word| {
                let path = Path::new(word);
                let candidate = if path.is_absolute() { path.to_path_buf() } else { launched_in?.join(path) };
                let resolved = candidate.canonicalize().ok().filter(|resolved| resolved.is_file());
                let named_place = candidate.parent().and_then(|parent| parent.canonicalize().ok()).zip(candidate.file_name()).map(|(parent, name)| parent.join(name)).filter(|place| !place.is_dir());
                [resolved, named_place].into_iter().flatten().find(|place| in_a_writable_folder(place))
            })
            .collect()
    };
    let mut named = Vec::new();
    if let Some(entry) = config.get("hooks.custom")
        && let Node::Table(hooks) = &entry.node
    {
        let launched_in = crate::sandbox::policy::configured_process_directory(config.get("hooks.working_directory").and_then(|entry| entry.node.as_str())).ok();
        for (name, entry) in hooks {
            let Node::Table(fields) = &entry.node else { continue; };
            let Some(command) = fields.get("command").and_then(|entry| entry.node.as_str()) else { continue; };
            let mut words = crate::sandbox::catastrophic::shell_tokens(command).unwrap_or_default();
            words.extend(command.split_whitespace().map(|word| word.trim_matches(['\'', '"']).to_string()));
            named.extend(inside(&words, launched_in.as_deref()).into_iter().map(|script| (format!("hook `{name}`"), script)));
        }
    }
    if let Some(entry) = config.get("mcp.servers")
        && let Node::Table(servers) = &entry.node
    {
        for (name, entry) in servers {
            let Node::Table(fields) = &entry.node else { continue; };
            let transport = fields.get("transport").and_then(|entry| entry.node.as_str()).map(crate::mcp::Transport::parse).unwrap_or(Some(crate::mcp::Transport::Stdio));
            if transport != Some(crate::mcp::Transport::Stdio) { continue; }
            let launched_in = crate::sandbox::policy::configured_process_directory(fields.get("working_directory").and_then(|entry| entry.node.as_str())).ok();
            let mut words: Vec<String> = fields.get("command").and_then(|entry| entry.node.as_str()).map(str::to_string).into_iter().collect();
            if let Some(Node::Array(args)) = fields.get("args").map(|entry| &entry.node) {
                words.extend(args.iter().filter_map(|arg| arg.as_str()).map(str::to_string));
            }
            named.extend(inside(&words, launched_in.as_deref()).into_iter().map(|script| (format!("server `{name}`"), script)));
        }
    }
    named.sort();
    named.dedup();
    named
}

pub(crate) struct OperatorInputs {
    pub named_paths: Vec<(String, std::path::PathBuf)>,
    pub scripts: Vec<(String, std::path::PathBuf)>,
    pub starts: Vec<(String, std::path::PathBuf)>,
    pub script_folders: Vec<(String, std::path::PathBuf)>,
    pub unnamed: Vec<(String, std::path::PathBuf)>,
    pub root_programs: Vec<(String, String)>,
    pub residuals: Vec<String>,
}

fn operator_entry_words(words: &[(String, bool)], shell: bool) -> Option<&[(String, bool)]> {
    let mut at = 0;
    for _ in 0..16 {
        let (program, plain) = words.get(at)?;
        if !plain { return None; }
        let named = program.rsplit('/').next()?;
        let wrapper = matches!(named, "env" | "nice" | "nohup")
            || shell && !program.contains('/') && matches!(named, "exec" | "command");
        if !wrapper { return Some(&words[at..]); }
        at += 1;
        if words.get(at).is_some_and(|(word, plain)| *plain && word == "--") { at += 1; }
        if words.get(at).is_none_or(|(word, plain)| !plain || word.starts_with('-') || word.contains('=')) { return None; }
    }
    None
}

fn operator_manifest_family(words: &[(String, bool)]) -> Option<String> {
    let (program, plain) = words.first()?;
    if !plain { return None; }
    let named = program.rsplit('/').next()?;
    if matches!(named, "python" | "python3") {
        if !words.get(1).is_some_and(|(word, plain)| *plain && word == "-m") { return None; }
        return words.get(2).filter(|(word, plain)| *plain && matches!(word.as_str(), "pip" | "pytest" | "build")).map(|(word, _)| word.clone());
    }
    matches!(named, "make" | "gmake" | "npm" | "yarn" | "pnpm" | "bun" | "cargo" | "pytest" | "pip" | "pip3" | "tox" | "just" | "task").then(|| named.to_string())
}

fn operator_launches(config: &crate::config::Config) -> Vec<(String, Option<std::path::PathBuf>)> {
    use crate::config::value::Node;
    let mut launches = Vec::new();
    if let Some(Node::Table(hooks)) = config.get("hooks.custom").map(|entry| &entry.node) {
        let folder = config.get("hooks.working_directory").and_then(|entry| entry.node.as_str()).map(std::path::PathBuf::from).filter(|folder| folder.is_absolute())
            .or_else(|| crate::sandbox::policy::configured_process_directory(config.get("hooks.working_directory").and_then(|entry| entry.node.as_str())).ok());
        for (name, entry) in hooks {
            if let Node::Table(fields) = &entry.node
                && fields.get("command").and_then(|entry| entry.node.as_str()).is_some()
            { launches.push((format!("hook `{name}`"), folder.clone())); }
        }
    }
    if let Some(Node::Table(servers)) = config.get("mcp.servers").map(|entry| &entry.node) {
        for (name, entry) in servers {
            let Node::Table(fields) = &entry.node else { continue; };
            let transport = fields.get("transport").and_then(|entry| entry.node.as_str()).map(crate::mcp::Transport::parse).unwrap_or(Some(crate::mcp::Transport::Stdio));
            if transport != Some(crate::mcp::Transport::Stdio) || fields.get("command").and_then(|entry| entry.node.as_str()).is_none() { continue; }
            let folder = fields.get("working_directory").and_then(|entry| entry.node.as_str()).map(std::path::PathBuf::from).filter(|folder| folder.is_absolute())
                .or_else(|| crate::sandbox::policy::configured_process_directory(fields.get("working_directory").and_then(|entry| entry.node.as_str())).ok());
            launches.push((format!("server `{name}`"), folder));
        }
    }
    launches
}

fn operator_launch_words(config: &crate::config::Config, runner: &str) -> Option<Vec<(String, bool)>> {
    use crate::config::value::Node;
    let (kind, name) = runner.split_once(" `")?;
    let name = name.trim_end_matches('`');
    let key = if kind == "server" { "mcp.servers" } else { "hooks.custom" };
    let Some(Node::Table(entries)) = config.get(key).map(|entry| &entry.node) else { return None; };
    let Some(Node::Table(fields)) = entries.get(name).map(|entry| &entry.node) else { return None; };
    let command = fields.get("command").and_then(|entry| entry.node.as_str())?;
    if kind == "server" {
        let mut words = vec![(command.to_string(), true)];
        if let Some(entry) = fields.get("args") {
            let Node::Array(args) = &entry.node else { return None; };
            for arg in args { words.push((arg.as_str()?.to_string(), true)); }
        }
        return Some(words);
    }
    let raw = crate::sandbox::catastrophic::shell_tokens_without_redirects(command)?;
    let mut commands = crate::sandbox::catastrophic::literal_commands(&raw.join(" "))?;
    if commands.len() != 1 { return None; }
    let words = commands.remove(0);
    if raw.len() != words.len() { return None; }
    Some(raw.iter().zip(words).map(|(raw, word)| {
        let plain = operator_input_word_is_plain(raw, &word);
        (word, plain)
    }).collect())
}

fn operator_input_word_is_plain(raw: &str, literal: &str) -> bool {
    raw == literal && !raw.contains(['\'', '"', '\\', '$', '`', '*', '?', '[', '{', '~'])
        || raw.strip_prefix('\'').and_then(|word| word.strip_suffix('\'')).is_some_and(|word| word == literal && !word.contains('\''))
        || raw.strip_prefix('"').and_then(|word| word.strip_suffix('"')).is_some_and(|word| word == literal && !word.contains(['"', '\\', '$', '`']))
}

pub(crate) fn operator_inputs(config: &crate::config::Config, cwd: &std::path::Path) -> OperatorInputs {
    let both_places = |path: &std::path::Path| -> Vec<std::path::PathBuf> {
        let lexical = path.ancestors().skip(1).find_map(|ancestor| {
            let canonical = ancestor.canonicalize().ok()?;
            let suffix = path.strip_prefix(ancestor).ok()?;
            if suffix.components().any(|part| !matches!(part, std::path::Component::Normal(_) | std::path::Component::CurDir)) { return None; }
            Some(canonical.join(suffix))
        });
        path.canonicalize().ok().into_iter().chain(lexical).chain(path.is_absolute().then(|| path.to_path_buf())).collect()
    };
    let launches = operator_launches(config);
    let starts: Vec<(String, std::path::PathBuf)> = launches.iter().flat_map(|(runner, folder)| folder.iter().flat_map(|folder| both_places(folder)).map(|folder| (runner.clone(), folder))).collect();
    let mut scripts = Vec::new();
    let mut script_folders = Vec::new();
    let mut root_programs = Vec::new();
    let mut readable = std::collections::HashSet::new();
    let mut pending = Vec::new();
    let mut unnamed = Vec::new();
    let interprets = |program: &str| matches!(program.rsplit('/').next(), Some("sh" | "bash" | "dash" | "python3" | "node"));
    for (runner, folder) in &starts {
        let Some(words) = operator_launch_words(config, runner) else { unnamed.push((runner.clone(), folder.clone())); continue; };
        let Some(words) = operator_entry_words(&words, runner.starts_with("hook `")) else { unnamed.push((runner.clone(), folder.clone())); continue; };
        let Some((program, program_plain)) = words.first() else { continue; };
        if let Some(family) = operator_manifest_family(words) { root_programs.push((runner.clone(), family)); }
        let operand = if interprets(program) {
            let at = if words.get(1).is_some_and(|(word, plain)| *plain && word == "--") { 2 } else { 1 };
            words.get(at).filter(|(word, _)| !word.starts_with('-'))
        } else if runner.starts_with("hook `") && matches!(program.as_str(), "." | "source") { words.get(1).filter(|(word, _)| !word.starts_with('-')) }
        else { words.first().filter(|(program, _)| program.contains('/')) };
        let Some((operand, operand_plain)) = operand else { continue; };
        if !program_plain || !operand_plain { unnamed.push((runner.clone(), folder.clone())); continue; }
        for script in both_places(&folder.join(operand)) {
            if let Some(parent) = script.parent() { script_folders.push((runner.clone(), parent.to_path_buf())); }
            scripts.push((runner.clone(), script.clone()));
            if pending.len() < 256 { pending.push((runner.clone(), script)); }
            else { unnamed.push((runner.clone(), folder.clone())); unnamed.push((runner.clone(), script.parent().unwrap_or(folder).to_path_buf())); }
        }
    }
    let mut inspected = std::collections::HashSet::new();
    let mut next = 0;
    while next < pending.len() && next < 256 {
        let (runner, script) = pending[next].clone();
        next += 1;
        if !inspected.insert((runner.clone(), script.clone())) { continue; }
        let start = starts.iter().find(|(owner, _)| owner == &runner).map(|(_, folder)| folder.as_path()).unwrap_or(std::path::Path::new("/"));
        let own_folder = script.parent().unwrap_or(start);
        let mut unknown = false;
        let source = match crate::tools::beneath::read_beneath_within(std::path::Path::new("/"), &script, 1_048_576).and_then(|bytes| String::from_utf8(bytes).map_err(|why| std::io::Error::new(std::io::ErrorKind::InvalidData, why))) {
            Ok(source) => source,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => { unnamed.push((runner.clone(), start.to_path_buf())); unnamed.extend(script_folders.iter().filter(|(owner, _)| owner == &runner).cloned()); continue; }
        };
        readable.insert(runner.clone());
        let mut folder_known = true;
        for line in source.lines().filter(|line| !line.trim_start().starts_with('#')).flat_map(crate::sandbox::classifier::segments) {
            let Some(raw) = crate::sandbox::catastrophic::shell_tokens_without_redirects(line) else { unknown = true; continue; };
            let Some(commands) = crate::sandbox::catastrophic::literal_commands(&raw.join(" ")) else { unknown = true; continue; };
            for words in &commands {
                let Some(program) = words.first() else { continue; };
                if matches!(program.as_str(), "cd" | "pushd" | "popd") { folder_known = false; continue; }
                if program.contains(['$', '`']) { unknown = true; continue; }
                let mut operands = Vec::new();
                let mut prefix = 1;
                if matches!(program.as_str(), "." | "source" | "exec") || interprets(program) {
                    let mut at = 1;
                    if (program == "exec" || interprets(program)) && words.get(at).is_some_and(|word| word == "--") { at += 1; }
                    if program == "exec" && words.get(at).is_some_and(|word| interprets(word)) {
                        at += 1;
                        if words.get(at).is_some_and(|word| word == "--") { at += 1; }
                    }
                    let Some(operand) = words.get(at).filter(|word| !word.starts_with('-')) else { unknown = true; continue; };
                    prefix = at;
                    operands.push((at, operand));
                } else if program.starts_with("./") { operands.push((0, program)); }
                else { continue; }
                let one_command = commands.len() == 1 && raw.len() == words.len();
                if !one_command || !(0..prefix).all(|at| raw.get(at).zip(words.get(at)).is_some_and(|(raw, word)| operator_input_word_is_plain(raw, word)))
                { unknown = true; continue; }
                for (at, operand) in operands {
                    if !folder_known && !std::path::Path::new(operand).is_absolute() { unknown = true; continue; }
                    if !raw.get(at).is_some_and(|raw| operator_input_word_is_plain(raw, operand)) { unknown = true; continue; }
                    for folder in [start, own_folder] {
                        let places = both_places(&folder.join(operand));
                        if places.is_empty() { unknown = true; }
                        for input in places {
                            if !scripts.iter().any(|(owner, path)| owner == &runner && path == &input) { scripts.push((runner.clone(), input.clone())); }
                            if pending.len() < 256 { pending.push((runner.clone(), input)); }
                            else { unknown = true; }
                        }
                    }
                }
            }
        }
        if unknown { unnamed.push((runner.clone(), start.to_path_buf())); unnamed.extend(script_folders.iter().filter(|(owner, _)| owner == &runner).cloned()); }
    }
    for (runner, _) in pending.iter().skip(next) {
        unnamed.extend(script_folders.iter().filter(|(owner, _)| owner == runner).cloned());
        if let Some((_, folder)) = starts.iter().find(|(owner, _)| owner == runner) { unnamed.push((runner.clone(), folder.clone())); }
    }
    scripts.sort();
    scripts.dedup();
    script_folders.sort();
    script_folders.dedup();
    let residuals = starts.iter().filter(|(runner, _)| !readable.contains(runner)).map(|(runner, folder)| {
        let setting = runner.strip_prefix("server `").map(|name| format!("mcp.servers.{}.working_directory", name.trim_end_matches('`'))).unwrap_or_else(|| "hooks.working_directory".to_string());
        format!("{runner} loads files below its start folder `{}` that Resolute cannot name. Those descendants are not protected as a whole project. The operator must review that program's project inputs or move its start folder outside writable projects and update {setting} in config.toml.", folder.display())
    }).collect();
    let named_paths = operator_named_paths(config, &[cwd.to_path_buf()]);
    OperatorInputs { named_paths, scripts, starts, script_folders, unnamed, root_programs, residuals }
}

pub(crate) fn scripts_agents_can_write(config: &Config, writable: &[PathBuf]) -> Vec<String> {
    let mut named = Vec::new();
    for project in writable.iter().filter_map(|project| project.canonicalize().ok()) {
        let inputs = operator_inputs(config, &project);
        named.extend(inputs.scripts.into_iter().filter(|(_, script)| script.starts_with(&project)).map(|(runner, script)| format!("{runner} runs {}", script.display())));
        named.extend(inputs.starts.into_iter().filter(|(_, folder)| folder.starts_with(&project)).map(|(runner, folder)| format!("{runner} starts in {}", folder.display())));
    }
    named.sort();
    named.dedup();
    named
}

pub(crate) fn operator_loader_residuals(config: &Config, project: &Path) -> Vec<String> {
    let mut residuals = operator_inputs(config, project).residuals;
    residuals.sort();
    residuals.dedup();
    residuals
}

fn process_argument_privacy(env: &Env) -> Result_ {
    let Ok(config) = &env.config else {
        return row("MCP", "Process argument privacy", Status::Yellow, "configuration unreadable; arguments not checked. Fix: resolute config check, then resolute doctor");
    };
    let faults = process_argument_faults(config);
    if faults.is_empty() {
        row("MCP", "Process argument privacy", Status::Green, "no credentials in server arguments or hook commands")
    } else {
        row("MCP", "Process argument privacy", Status::Red, faults.join(" "))
    }
}

fn configured_server_confinement(env: &Env) -> Result_ {
    let config = match env.config {
        Ok(config) => config,
        Err(_) => {
            return row(
                "MCP",
                "Configured server confinement",
                Status::Yellow,
                "configuration unreadable; local servers unknown",
            );
        }
    };
    let local: Vec<String> = crate::mcp::stdio::configured_with_faults(config)
        .0
        .into_iter()
        .filter(|server| server.transport == crate::mcp::Transport::Stdio)
        .map(|server| server.name)
        .collect();
    let exposed = scripts_agents_can_write(config, &crate::projects::known_projects(env.layout.root()));
    if !exposed.is_empty() {
        return row(
            "MCP",
            "Configured server confinement",
            Status::Yellow,
            format!(
                "configured hooks and stdio servers run unconfined with your access, and these run a script or start inside a project listed on the Projects page, which agents can write, so an agent can change what runs: {}. Fix: move each script and start folder outside every project and point the hook or server at the new place",
                exposed.join("; ")
            ),
        );
    }
    if local.is_empty() {
        return row(
            "MCP",
            "Configured server confinement",
            Status::Green,
            "no configured stdio servers; configured hooks also run unconfined by operator policy",
        );
    }
    row(
        "MCP",
        "Configured server confinement",
        Status::Yellow,
        format!(
            "{} stdio server(s) run unconfined by operator policy; configured hooks also run unconfined; no confined form is currently offered: {}",
            local.len(),
            local.join(", ")
        ),
    )
}

fn the_ollama_serving(base_url: &str) -> Option<String> {
    if !crate::cli::providers::is_on_this_machine(base_url) {
        return None;
    }
    let url = reqwest::Url::parse(base_url).ok()?;
    Some(format!("{}://{}:{}", url.scheme(), url.host_str()?, url.port_or_known_default()?))
}

pub struct Host<'a> {
    pub layout: &'a Layout,
    pub config: Option<&'a Config>,
}

impl Probe for Host<'_> {
    fn models_ollama_lists(&self) -> Option<Vec<String>> {
        use crate::setup::model::OllamaSource;
        let config = self.config?;
        let text = |key: &str| config.get(key).and_then(|entry| entry.node.as_str().map(str::to_string));
        if text("model.backend").as_deref() != Some("ollama") {
            return None;
        }
        let base_url = text("model.base_url")
            .filter(|url| !url.trim().is_empty())
            .or_else(|| crate::cli::providers::find_listed(Some(config), "ollama").map(|held| held.base_url))?;
        crate::setup::model::OllamaAt(Some(the_ollama_serving(&base_url)?)).installed_models()
    }

    fn daemon(&self) -> DaemonState {
        match crate::daemon::pidfile::daemon_at(&self.layout.pid()) {
            crate::daemon::pidfile::Daemon::Live(_) if self.layout.socket().exists() => DaemonState::Up,
            crate::daemon::pidfile::Daemon::Live(_) => DaemonState::Starting,
            crate::daemon::pidfile::Daemon::NotRunning => DaemonState::Down,
            crate::daemon::pidfile::Daemon::CannotTell(_) => DaemonState::CannotTell,
        }
    }

    fn resolve(&self, host: Option<&str>) -> Reach {
        let Some(host) = host else {
            return Reach::NothingToReach;
        };
        if a_loopback_address(host) {
            return Reach::Reached;
        }
        let owned = host.to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::net::ToSocketAddrs;
            let started = std::time::Instant::now();
            let ok = (owned.as_str(), 443u16)
                .to_socket_addrs()
                .is_ok_and(|mut addrs| addrs.next().is_some());
            let _ = tx.send((ok, started.elapsed()));
        });
        match rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok((true, took)) if took < std::time::Duration::from_secs(1) => Reach::Reached,
            Ok((true, _)) => Reach::Slow,
            Ok((false, _)) => Reach::Failed,
            Err(_) => Reach::Failed,
        }
    }

    fn system_resolves(&self, host: &str) -> bool {
        system_resolves_from(host, &|program, host| {
            let mut command = std::process::Command::new(program);
            command.args(["--", "hosts", host]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            let output = crate::sandbox::run::bounded_under(
                command, std::time::Duration::from_secs(5),
                crate::sandbox::run::Posture { sandboxed: false, waiver: crate::sandbox::run::Waiver::None },
                &Default::default(),
            ).ok()?;
            (output.exit_code == Some(0) && !output.timed_out).then_some(output.stdout)
        })
    }

    fn takes_a_connection(&self, backend: Option<(&str, u16)>) -> Reach {
        let Some((host, port)) = backend else {
            return Reach::NothingToReach;
        };
        let owned = host.to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::net::ToSocketAddrs;
            let started = std::time::Instant::now();
            let took_it = (owned.as_str(), port)
                .to_socket_addrs()
                .ok()
                .into_iter()
                .flatten()
                .any(|address| {
                    std::net::TcpStream::connect_timeout(
                        &address,
                        std::time::Duration::from_secs(2),
                    )
                    .is_ok()
                });
            let _ = tx.send((took_it, started.elapsed()));
        });
        match rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok((true, took)) if took < std::time::Duration::from_secs(1) => Reach::Reached,
            Ok((true, _)) => Reach::Slow,
            Ok((false, _)) => Reach::Failed,
            Err(_) => Reach::Failed,
        }
    }

    fn mcp(&self) -> (usize, usize) {
        let Some(config) = self.config else {
            return (0, 0);
        };
        let registry = crate::mcp::stdio::Registry::connect_all(config);
        (
            registry.servers.len() + registry.failed.len(),
            registry.servers.len(),
        )
    }
}

pub fn bundle(env: &Env, results: &[Result_]) -> serde_json::Value {
    serde_json::json!({
        "daemon_version": env!("CARGO_PKG_VERSION"),
        "os": os_description(),
        "kernel_version": env.survey.kernel.release.clone().unwrap_or_else(|| "unknown".into()),
        "config": env
            .config
            .ok()
            .map(crate::config::render_show)
            .unwrap_or_else(|| "(config did not load)".into()),
        "checks": results
            .iter()
            .map(|r| serde_json::json!({
                "category": r.check.category,
                "check": r.check.name,
                "status": r.status.as_str(),
                "current": r.current,
                "expected": r.check.green,
            }))
            .collect::<Vec<_>>(),
        "summary": summary(results),
        "log_tail": log_tail(env.layout, SUPPORT_BUNDLE_LOG_LINES),
    })
}

fn os_description() -> String {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|body| {
            body.lines()
                .find_map(|line| line.strip_prefix("PRETTY_NAME=").map(str::to_string))
        })
        .map(|name| name.trim_matches('"').to_string())
        .unwrap_or_else(|| format!("{} {}", std::env::consts::OS, std::env::consts::ARCH))
}

fn log_tail(layout: &Layout, lines: usize) -> Vec<String> {
    let Ok(body) = std::fs::read_to_string(layout.daemon_log()) else {
        return Vec::new();
    };
    let paths = crate::config::load::Paths::for_the_daemon(layout.root());
    let redactor = match crate::config::load(&paths) {
        Ok(config) => crate::sandbox::redaction::from_config(Some(&config)),
        Err(_) => crate::sandbox::redaction::from_the_files(&paths),
    };
    let all: Vec<&str> = body.lines().collect();
    all[all.len().saturating_sub(lines)..]
        .iter()
        .map(|line| redactor.redact(line).0)
        .collect()
}

pub struct Repair {
    pub check: &'static str,
    pub outcome: String,
    pub repaired: bool,
}

pub fn apply_fixes(env: &Env, results: &[Result_]) -> Vec<Repair> {
    let mut out = Vec::new();
    for result in results.iter().filter(|r| r.status != Status::Green) {
        if result.check.name == "Config valid" {
            out.push(Repair {
                check: result.check.name,
                outcome: "not fixed: --fix does not edit config.toml. Unknown or unusable keys are ignored and not in force; remove them to clear the warning."
                    .to_string(),
                repaired: false,
            });
            continue;
        }
        let repair = match result.check.fixable {
            Fixable::Automatic(_) => automatic(env, result.check.name),
            Fixable::Suggest(_) if result.check.name == "Model configured" && env.config.is_err() => Repair {
                check: result.check.name,
                outcome: "not fixed: configuration does not load. Why: resolute config check".to_string(),
                repaired: false,
            },
            Fixable::Suggest(_) if result.check.name == "Process running" && result.current == CANNOT_TELL => Repair {
                check: result.check.name,
                outcome: "not fixed: daemon state unknown (see the row)".to_string(),
                repaired: false,
            },
            Fixable::Suggest(_) if result.check.name == "Process running" && result.current != NEVER_STARTED => Repair {
                check: result.check.name,
                outcome: "not fixed: a daemon is already running (see the row)"
                    .to_string(),
                repaired: false,
            },
            Fixable::Suggest(_) if result.check.name == "Service unit" && result.current == NO_USER_MANAGER => Repair {
                check: result.check.name,
                outcome: format!("not fixable by doctor: {NO_USER_MANAGER}"),
                repaired: false,
            },
            Fixable::Suggest(_) if result.check.name == "Service unit" && result.current.contains("systemctl --user cat ") => Repair {
                check: result.check.name,
                outcome: format!("not fixed. {}", result.current),
                repaired: false,
            },
            Fixable::Suggest(command) => Repair {
                check: result.check.name,
                outcome: format!("not fixed. Run: {command}"),
                repaired: false,
            },
            Fixable::No => Repair {
                check: result.check.name,
                outcome: "not fixable by doctor".to_string(),
                repaired: false,
            },
        };
        out.push(repair);
    }
    out
}

fn automatic(env: &Env, name: &'static str) -> Repair {
    match name {
        "Task index" => match crate::cli::team_cmd::rebuild_the_task_index(env.layout) {
            Ok(count) => Repair {
                check: name,
                outcome: format!(
                    "rebuilt {} from the session logs: {count} task(s)",
                    env.layout
                        .tasks()
                        .join(crate::agents::tasks::INDEX_FILE)
                        .display()
                ),
                repaired: true,
            },
            Err(why) => Repair {
                check: name,
                outcome: why,
                repaired: false,
            },
        },
        other => Repair {
            check: other,
            outcome: "no automatic fix is implemented".to_string(),
            repaired: false,
        },
    }
}
fn a_loopback_address(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_support_bundle_carries_no_configured_secret_from_the_daemon_log() {
        let root = crate::storage::scratch::root().join(format!("doctor-bundle-log-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(&root);
        let secret = "kept-in-config-but-logged-30091177";
        std::fs::write(layout.config(), format!("[secrets]\nplatform_token = \"{secret}\"\n")).unwrap();
        std::fs::write(layout.daemon_log(), format!("[1] [error] the platform refused token {secret}\n[2] [info] fine\n")).unwrap();
        let tail = super::log_tail(&layout, 10);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(tail.len(), 2, "the control failed: the tail is not the log: {tail:?}");
        assert!(
            tail.iter().all(|line| !line.contains(secret)),
            "the bundle the operator is told is shareable carries a configured secret from the daemon log: {tail:?}"
        );
    }

    #[test]
    fn a_configuration_that_does_not_load_still_keeps_its_secrets_out_of_the_bundle() {
        let root = crate::storage::scratch::root().join(format!("doctor-bundle-unloaded-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(&root);
        let inline = "inline-model-key-in-a-broken-config-55120931";
        let filed = "kept-in-the-secrets-file-only-88412077";
        std::fs::write(
            layout.config(),
            format!("[model]\napi_key = \"{inline}\"\n[secrets]\nplatform_token = \"${{RESOLUTE_FIXTURE_NEVER_SET_4410}}\"\n"),
        )
        .unwrap();
        std::fs::write(root.join("secrets.toml"), format!("deploy_token = \"{filed}\"\n")).unwrap();
        std::fs::write(layout.daemon_log(), format!("[1] [error] refused {inline}\n[2] [error] refused {filed}\n[3] [info] fine\n")).unwrap();
        let loaded = crate::config::load(&crate::config::load::Paths::for_the_daemon(layout.root()));
        let tail = super::log_tail(&layout, 10);
        let _ = std::fs::remove_dir_all(&root);
        assert!(loaded.is_err(), "the control failed: the configuration loaded, so the fallback was never reached");
        assert_eq!(tail.len(), 3, "the control failed: the tail is not the log: {tail:?}");
        assert!(
            tail.iter().all(|line| !line.contains(inline) && !line.contains(filed)),
            "a configuration that does not load let its secrets into the bundle: {tail:?}"
        );
    }

    #[test]
    fn a_name_that_starts_like_a_loopback_address_is_not_taken_for_one() {
        for loopback in ["localhost", "127.0.0.1", "127.1.2.3", "::1", "[::1]"] {
            assert!(a_loopback_address(loopback), "the control failed: {loopback}");
        }
        for name in ["127.example.net", "127.0.0.1.nip.io", "localhost.example.com", "::1.example"] {
            assert!(!a_loopback_address(name), "`{name}` would be reported reachable without being resolved");
        }
    }

    use super::*;

    #[test]
    fn a_backend_resolved_only_by_the_system_names_nss_and_the_repair() {
        struct Resolver { system: bool, reach: Reach, calls: std::cell::Cell<usize> }
        impl Probe for Resolver {
            fn daemon(&self) -> DaemonState { DaemonState::Down }
            fn resolve(&self, host: Option<&str>) -> Reach {
                assert_eq!(host, Some("backend.example.test"));
                self.reach
            }
            fn system_resolves(&self, host: &str) -> bool {
                assert_eq!(host, "backend.example.test");
                self.calls.set(self.calls.get() + 1);
                self.system
            }
            fn takes_a_connection(&self, _: Option<(&str, u16)>) -> Reach { Reach::NothingToReach }
            fn mcp(&self) -> (usize, usize) { (0, 0) }
        }
        let layout = Layout::at("/unused");
        let survey = bare_survey();
        let config = crate::config::from_str_for_test("[model]\nbase_url = \"http://backend.example.test:11434\"\n");
        for (reach, system) in [(Reach::Reached, true), (Reach::Slow, true), (Reach::Failed, true), (Reach::Failed, false)] {
            let probe = Resolver { system, reach, calls: std::cell::Cell::new(0) };
            let env = Env { layout: &layout, project_root: Path::new("/unused"), config: Ok(&config), survey: &survey, probe: &probe };
            let result = dns(&env);
            let expected = match reach { Reach::Reached => Status::Green, Reach::Slow => Status::Yellow, _ => Status::Red };
            assert_eq!(result.status, expected);
            assert!(result.current.contains("backend.example.test"));
            if system && reach == Reach::Failed {
                for phrase in ["system through NSS", "not for Resolute", "split DNS", "use the address", "/etc/hosts", "operator"] {
                    assert!(result.current.contains(phrase), "{}", result.current);
                }
            } else {
                if reach == Reach::Failed { assert!(result.current.contains("does not resolve")); }
                assert!(!result.current.contains("through NSS"));
            }
            assert_eq!(probe.calls.get(), usize::from(reach == Reach::Failed));
        }
    }


    fn result(category: &str, name: &str, status: Status) -> Result_ {
        Result_ {
            check: check(category, name).unwrap(),
            status,
            current: "measured".into(),
        }
    }

    #[test]
    fn an_update_record_the_next_start_cannot_finish_is_named_and_one_it_can_is_not() {
        let root = crate::storage::scratch::root().join(format!("doctor-stuck-update-{}", crate::session::live::new_id()));
        let installed = root.join("resolute");
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::write(&installed, b"the installed release").unwrap();
        let record = root.join("resolute.unconfirmed");
        let digest = |bytes: &[u8]| { use sha2::Digest; sha2::Sha256::digest(bytes).to_vec() };
        let attempt = |placed: &[u8]| serde_json::json!({"version": "9.9.9", "original": digest(b"an older release"), "placed": digest(placed), "home": null}).to_string();
        let layout = Layout::at(root.join("home"));
        let clean = stuck_records(&layout, Some(&installed));
        std::fs::write(&record, attempt(b"the installed release")).unwrap();
        let finishable = stuck_records(&layout, Some(&installed));
        std::fs::write(&record, attempt(b"a release nobody installed")).unwrap();
        let changed = stuck_records(&layout, Some(&installed));
        for phase in [1, 2] {
            let mut value: serde_json::Value = serde_json::from_str(&attempt(b"a release nobody installed")).unwrap();
            value["phase"] = phase.into();
            std::fs::write(&record, value.to_string()).unwrap();
            let obsolete = stuck_records(&layout, Some(&installed));
            assert_eq!(obsolete.status, Status::Green, "an obsolete decided record was called stuck: {}", obsolete.current);
            value[if phase == 1 { "original" } else { "placed" }] = serde_json::json!(digest(b"the installed release"));
            std::fs::write(&record, value.to_string()).unwrap();
            let mismatch = stuck_records(&layout, Some(&installed));
            assert_eq!(mismatch.status, Status::Red, "a mismatched decided placement was cleared: {}", mismatch.current);
            assert!(mismatch.current.contains("decided placement") && mismatch.current.contains(&crate::storage::set_aside_step(&record)), "{}", mismatch.current);
        }
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(clean.status, Status::Green, "{}", clean.current);
        assert_eq!(finishable.status, Status::Green, "a record the next start finishes was called stuck: {}", finishable.current);
        assert_eq!(changed.status, Status::Green, "an obsolete record the next start moves aside was called stuck: {}", changed.current);
    }

    #[test]
    fn the_namespace_row_warns_about_a_running_daemons_kept_answer_only_when_one_is_running() {
        struct Daemon(DaemonState);
        impl Probe for Daemon {
            fn daemon(&self) -> DaemonState {
                self.0
            }
            fn resolve(&self, _host: Option<&str>) -> Reach {
                Reach::NothingToReach
            }
            fn takes_a_connection(&self, _backend: Option<(&str, u16)>) -> Reach {
                Reach::NothingToReach
            }
            fn mcp(&self) -> (usize, usize) {
                (0, 0)
            }
        }
        let dir = crate::storage::scratch::root().join(format!(
            "doctor-kept-answer-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let survey = crate::install::requirements::Survey {
            arch: crate::install::requirements::Arch::X86_64,
            ram_bytes: None,
            free_disk_bytes: None,
            cores: 1,
            sse42: Some(true),
            kernel: crate::install::requirements::Kernel {
                release: Some("test".into()),
                user_namespaces: true,
                mount_namespaces: false,
                network_namespaces: false,
                pid_namespaces: false,
                seccomp: false,
            },
        };
        let readable = crate::config::from_str_for_test("");
        let namespaces = |state: DaemonState| {
            let probe = Daemon(state);
            sandbox(&Env {
                layout: &layout,
                project_root: &dir,
                config: Ok(&readable),
                survey: &survey,
                probe: &probe,
            })
            .into_iter()
            .find(|found| found.check.name == "Namespace support")
            .expect("the sandbox section names its namespace row")
            .current
        };

        let up = namespaces(DaemonState::Up);
        assert!(
            up.contains("resolute daemon stop"),
            "an operator reading this with a daemon up is told how to make it agree: {up}"
        );
        assert!(
            up.contains("Filesystem escape") && up.contains("resolute setup")
                && (crate::sandbox::landlock::abi() < 3 || (up.contains("Landlock") && !up.contains("whatever this account can"))),
            "the row sends the operator to the vector that owns this answer: {up}"
        );
        assert!(
            crate::security::threat::vector("Filesystem escape").is_some(),
            "the row names a vector the threat model no longer carries"
        );
        let down = namespaces(DaemonState::Down);
        assert!(
            !down.contains("resolute daemon stop"),
            "there is nothing to restart and the row says so by staying quiet: {down}"
        );
        assert!(
            down.contains("kernel lists"),
            "the control: the same row, same kernel, is otherwise the one measured: {down}"
        );
    }

    #[test]
    fn the_model_row_after_setup_agrees_with_what_setup_said_and_names_the_same_next_step() {
        struct Nothing;
        impl Probe for Nothing {
            fn daemon(&self) -> DaemonState {
                DaemonState::Down
            }
            fn resolve(&self, _host: Option<&str>) -> Reach {
                Reach::NothingToReach
            }
            fn takes_a_connection(&self, _backend: Option<(&str, u16)>) -> Reach {
                Reach::NothingToReach
            }
            fn mcp(&self) -> (usize, usize) {
                (0, 0)
            }
        }
        let dir = crate::storage::scratch::root().join(format!(
            "doctor-model-row-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let survey = crate::install::requirements::Survey {
            arch: crate::install::requirements::Arch::X86_64,
            ram_bytes: None,
            free_disk_bytes: None,
            cores: 1,
            sse42: Some(true),
            kernel: crate::install::requirements::Kernel {
                release: Some("test".into()),
                user_namespaces: false,
                mount_namespaces: false,
                network_namespaces: false,
                pid_namespaces: false,
                seccomp: false,
            },
        };
        let configured = crate::config::from_str_for_test("[model]\nbackend = \"openrouter\"\nid = \"some/model\"\n");
        let empty = crate::config::from_str_for_test("");
        let row = |config: &Config| {
            model_configured(&Env { layout: &layout, project_root: &dir, config: Ok(config), survey: &survey, probe: &Nothing })
        };
        let after_setup = row(&configured);
        let before_setup = row(&empty);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(after_setup.status, Status::Green, "a model setup configured and runs use is not green: {}", after_setup.current);
        assert!(after_setup.current.contains("some/model"), "{}", after_setup.current);
        assert_eq!(before_setup.status, Status::Red);
        assert!(before_setup.current.contains("resolute setup model"), "the next step is not the one every other message names: {}", before_setup.current);
    }

    #[test]
    fn a_model_key_written_into_config_toml_still_loads_and_doctor_names_it_once() {
        struct Nothing;
        impl Probe for Nothing {
            fn daemon(&self) -> DaemonState {
                DaemonState::Down
            }
            fn resolve(&self, _host: Option<&str>) -> Reach {
                Reach::NothingToReach
            }
            fn takes_a_connection(&self, _backend: Option<(&str, u16)>) -> Reach {
                Reach::NothingToReach
            }
            fn mcp(&self) -> (usize, usize) {
                (0, 0)
            }
        }
        let dir = crate::storage::scratch::root().join(format!("doctor-plain-key-{}", crate::session::live::new_id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), "[model]\nbackend = \"openrouter\"\nid = \"some/model\"\napi_key = \"plain-key-typed-into-the-file\"\n").unwrap();
        let layout = Layout::at(&dir);
        let survey = crate::install::requirements::Survey {
            arch: crate::install::requirements::Arch::X86_64,
            ram_bytes: None,
            free_disk_bytes: None,
            cores: 1,
            sse42: Some(true),
            kernel: crate::install::requirements::Kernel {
                release: Some("test".into()),
                user_namespaces: false,
                mount_namespaces: false,
                network_namespaces: false,
                pid_namespaces: false,
                seccomp: false,
            },
        };
        let loaded = crate::config::load_for_the_daemon(&dir);
        let said = loaded.as_ref().ok().map(|config| model_configured(&Env { layout: &layout, project_root: &dir, config: Ok(config), survey: &survey, probe: &Nothing }));
        let without_a_key = crate::config::from_str_for_test("[model]\nbackend = \"openrouter\"\nid = \"some/model\"\n");
        let control = model_configured(&Env { layout: &layout, project_root: &dir, config: Ok(&without_a_key), survey: &survey, probe: &Nothing });
        let _ = std::fs::remove_dir_all(&dir);
        let said = said.unwrap_or_else(|| panic!("a config.toml holding the model's key no longer loads: {:?}", loaded.err()));
        assert!(said.current.contains("plain text") && said.current.contains("config.toml") && said.current.contains("secrets.toml"), "doctor does not say the key sits in config.toml in plain text, or how to move it: {}", said.current);
        assert_eq!(said.status, Status::Yellow, "{}", said.current);
        assert_eq!(said.current.matches("plain text").count(), 1, "{}", said.current);
        assert!(!said.current.contains("plain-key-typed-into-the-file"), "doctor printed the key itself: {}", said.current);
        assert!(!control.current.contains("plain text") && control.status == Status::Green, "the control failed: a config with no key in it was called plain text: {}", control.current);
    }

    #[test]
    fn the_dashboard_https_row_says_plain_http_on_the_network_and_a_key_others_can_read() {
        struct Nothing;
        impl Probe for Nothing {
            fn daemon(&self) -> DaemonState {
                DaemonState::Down
            }
            fn resolve(&self, _host: Option<&str>) -> Reach {
                Reach::NothingToReach
            }
            fn takes_a_connection(&self, _backend: Option<(&str, u16)>) -> Reach {
                Reach::NothingToReach
            }
            fn mcp(&self) -> (usize, usize) {
                (0, 0)
            }
        }
        let dir = crate::storage::scratch::root().join(format!("doctor-dashboard-https-{}", crate::session::live::new_id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let survey = crate::install::requirements::Survey {
            arch: crate::install::requirements::Arch::X86_64,
            ram_bytes: None,
            free_disk_bytes: None,
            cores: 1,
            sse42: Some(true),
            kernel: crate::install::requirements::Kernel {
                release: Some("test".into()),
                user_namespaces: false,
                mount_namespaces: false,
                network_namespaces: false,
                pid_namespaces: false,
                seccomp: false,
            },
        };
        let said = |text: &str| {
            let config = crate::config::from_str_for_test(text);
            dashboard_https(&Env { layout: &layout, project_root: &dir, config: Ok(&config), survey: &survey, probe: &Nothing })
        };
        let loopback = said("");
        assert_eq!(loopback.status, Status::Green, "{}", loopback.current);
        let unconsented = said("[dashboard]\nbind = \"192.0.2.10\"\ntls = \"off\"\n");
        assert_eq!(unconsented.status, Status::Red, "{}", unconsented.current);
        assert!(unconsented.current.contains("dashboard.plain_http_on_the_network = true"), "{}", unconsented.current);
        let consented = said("[dashboard]\nbind = \"192.0.2.10\"\ntls = \"off\"\nplain_http_on_the_network = true\n");
        assert_eq!(consented.status, Status::Yellow, "{}", consented.current);
        assert!(consented.current.contains("clear text"), "{}", consented.current);
        let before = said("[dashboard]\nbind = \"192.0.2.10\"\n");
        assert_eq!(before.status, Status::Green, "{}", before.current);
        assert!(before.current.contains("next daemon start"), "{}", before.current);
        let names = crate::daemon::dashboard_tls::Names::for_listener("192.0.2.10", "", &[], None);
        let made = crate::daemon::dashboard_tls::certificate_for(&dir, &names).unwrap();
        let served = said("[dashboard]\nbind = \"192.0.2.10\"\n");
        assert!(served.status == Status::Green && served.current.contains(&made.fingerprint), "the row does not show the fingerprint the browser is shown: {}", served.current);
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(crate::daemon::dashboard_tls::key_path(&dir), std::fs::Permissions::from_mode(0o644)).unwrap();
        let exposed = said("[dashboard]\nbind = \"192.0.2.10\"\n");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(exposed.status, Status::Red, "{}", exposed.current);
        assert!(exposed.current.contains("chmod 600"), "{}", exposed.current);
    }

    #[test]
    fn the_prompt_policy_row_does_not_claim_every_server_asks_when_it_cannot_read_the_config() {
        struct Nothing;
        impl Probe for Nothing {
            fn daemon(&self) -> DaemonState {
                DaemonState::Down
            }
            fn resolve(&self, _host: Option<&str>) -> Reach {
                Reach::NothingToReach
            }
            fn takes_a_connection(&self, _backend: Option<(&str, u16)>) -> Reach {
                Reach::NothingToReach
            }
            fn mcp(&self) -> (usize, usize) {
                (0, 0)
            }
        }
        let dir = crate::storage::scratch::root().join(format!(
            "doctor-prompt-policy-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let probe = Nothing;
        let survey = crate::install::requirements::Survey {
            arch: crate::install::requirements::Arch::X86_64,
            ram_bytes: None,
            free_disk_bytes: None,
            cores: 1,
            sse42: Some(true),
            kernel: crate::install::requirements::Kernel {
                release: Some("test".into()),
                user_namespaces: false,
                mount_namespaces: false,
                network_namespaces: false,
                pid_namespaces: false,
                seccomp: false,
            },
        };

        let readable = crate::config::from_str_for_test("");
        let green = prompt_policy(&Env {
            layout: &layout,
            project_root: &dir,
            config: Ok(&readable),
            survey: &survey,
            probe: &probe,
        });
        assert_eq!(green.status, Status::Green);

        let failure = crate::config::LoadError {
            diagnostics: crate::config::diag::Diagnostics::default(),
        };
        let unknown = prompt_policy(&Env {
            layout: &layout,
            project_root: &dir,
            config: Err(&failure),
            survey: &survey,
            probe: &probe,
        });
        assert_ne!(
            unknown.status,
            Status::Green,
            "the row is green about the most consequential setting in the file \
             at the moment the binary cannot read that file"
        );
        assert!(
            !unknown.current.contains("every configured server asks"),
            "it asserts every server prompts without having read the config: {}",
            unknown.current
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_filter_that_covers_the_whole_declared_table_is_green_and_says_so() {
        let all: Vec<&str> = crate::sandbox::policy::BLOCKED_SYSCALLS
            .iter()
            .map(|(name, _)| *name)
            .collect();
        let row = seccomp_coverage_row(&all, true);
        assert_eq!(row.status, Status::Green);
        assert!(
            row.current.contains("36 syscalls blocked"),
            "{}",
            row.current
        );
        assert!(
            row.current.contains("ptrace") && row.current.contains("chroot"),
            "the operator has to be told what the list is, and an installed copy carries no SECURITY.md: {}",
            row.current
        );
    }

    #[test]
    fn a_filter_that_cannot_be_installed_refuses_every_tool_even_with_full_coverage() {
        let all: Vec<&str> = crate::sandbox::policy::BLOCKED_SYSCALLS
            .iter()
            .map(|(name, _)| *name)
            .collect();
        let row = seccomp_coverage_row(&all, false);
        assert!(
            !row.current.contains("running unfiltered"),
            "a tool launch installs the same filter before exec and is refused when it does not install, \
             and the row says tools run unfiltered: {}",
            row.current
        );
        assert_eq!(row.status, Status::Red, "{}", row.current);
        assert!(row.current.contains("refused") && row.current.contains("report it"), "{}", row.current);
    }

    #[test]
    fn the_probe_installs_a_real_filter_on_this_host() {
        assert!(
            seccomp_installs(),
            "seccomp could not be installed in a forked child on this host"
        );
    }

    #[test]
    fn a_filter_missing_a_declared_syscall_is_yellow_and_names_it() {
        let short: Vec<&str> = crate::sandbox::policy::BLOCKED_SYSCALLS
            .iter()
            .map(|(name, _)| *name)
            .filter(|name| *name != "kcmp" && *name != "bpf")
            .collect();
        let row = seccomp_coverage_row(&short, true);
        assert_eq!(
            row.status,
            Status::Yellow,
            "a filter covering less than the declared table must not be green: {}",
            row.current
        );
        assert!(row.current.contains("kcmp"), "{}", row.current);
        assert!(row.current.contains("bpf"), "{}", row.current);
        assert!(
            row.current.contains("2 of 36 syscalls cannot be blocked"),
            "{}",
            row.current
        );
        assert!(
            row.current.contains("No setting fixes this"),
            "{}",
            row.current
        );
    }

    #[test]
    fn a_home_bind_with_no_address_is_yellow_and_names_the_setting_and_a_found_one_is_green() {
        let unfound = dashboard_home_address("home", Some(Err("this machine has no IPv4 default route".to_string())));
        assert_eq!(unfound.status, Status::Yellow, "{}", unfound.current);
        assert!(unfound.current.contains("no IPv4 default route") && unfound.current.contains("resolute config set dashboard.bind"), "{}", unfound.current);
        let found = dashboard_home_address("home", Some(Ok(crate::daemon::home_address::Found { interface: "eth0".to_string(), address: "192.168.1.20".parse().unwrap() })));
        assert_eq!(found.status, Status::Green);
        assert!(found.current.contains("192.168.1.20 (eth0)"), "{}", found.current);
        let loopback = dashboard_home_address("127.0.0.1", None);
        assert_eq!(loopback.status, Status::Green);
    }

    #[test]
    fn a_firewall_that_drops_the_dashboard_port_is_yellow_with_its_command_and_loopback_is_not_checked() {
        use crate::setup::firewall::Firewall;
        let drops = |port: u16| Firewall::Drops { by: "ufw", opens: format!("sudo ufw allow {port}/tcp") };
        let closed = dashboard_firewall("home", 1782, &drops);
        assert_eq!(closed.status, Status::Yellow, "{}", closed.current);
        assert!(closed.current.contains("`sudo ufw allow 1782/tcp`"), "{}", closed.current);
        let open = dashboard_firewall("192.168.1.20", 1776, &|_| Firewall::NoneActive);
        assert_eq!(open.status, Status::Green, "{}", open.current);
        let asked = std::cell::Cell::new(false);
        let watched = |port: u16| { asked.set(true); drops(port) };
        let kept = dashboard_firewall("127.0.0.1", 1776, &watched);
        assert_eq!(kept.status, Status::Green);
        assert!(!asked.get(), "a dashboard kept on this machine ran the firewall check");
    }

    #[test]
    fn the_table_carries_every_declared_check_and_the_categories_stay_in_order() {
        assert_eq!(CHECKS.len(), 44);
        assert_eq!(
            categories(),
            vec![
                "Daemon",
                "Sandbox",
                "Model",
                "Memory",
                "Network",
                "Platform",
                "MCP",
                "Dashboard",
                "Skills",
                "Contributions",
                "Tasks",
                "Setup"
            ]
        );
    }

    #[test]
    fn every_check_declares_all_three_statuses() {
        for check in CHECKS {
            assert!(!check.green.is_empty(), "{}", check.name);
            assert!(!check.yellow.is_empty(), "{}", check.name);
            assert!(!check.red.is_empty(), "{}", check.name);
        }
    }

    #[test]
    fn no_check_is_declared_twice() {
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for check in CHECKS {
            let key = (check.category, check.name);
            assert!(!seen.contains(&key), "{key:?} appears twice");
            seen.push(key);
        }
    }

    #[test]
    fn the_daemon_and_sandbox_categories_carry_what_they_declare() {
        assert_eq!(CHECKS.iter().filter(|c| c.category == "Daemon").count(), 13);
        assert_eq!(CHECKS.iter().filter(|c| c.category == "Sandbox").count(), 10);
    }

    #[test]
    fn a_correct_default_install_exits_zero_while_still_reporting_its_reds() {
        let fresh = vec![
            result("Daemon", "Process running", Status::Red),
            result("MCP", "Connected servers", Status::Red),
            result("Model", "Model configured", Status::Green),
        ];
        assert_eq!(exit(&fresh), super::super::Exit::Success);
        assert_eq!(summary(&fresh), "1 green, 0 yellow, 2 red.");
    }

    #[test]
    fn a_red_that_is_a_real_fault_still_exits_non_zero() {
        for (category, name) in [
            ("Daemon", "Config valid"),
            ("Sandbox", "Seccomp support"),
            ("Model", "Backend reachable"),
            ("Memory", "Data dir writable"),
        ] {
            let results = vec![
                result("Daemon", "Process running", Status::Red),
                result(category, name, Status::Red),
            ];
            assert_eq!(
                exit(&results),
                super::super::Exit::General,
                "a red on `{name}` must fail the health check"
            );
        }
    }

    #[test]
    fn a_hook_or_server_running_a_script_agents_can_write_is_named() {
        let root = crate::storage::scratch::root().join(format!("doctor-writable-scripts-{}-{}", std::process::id(), crate::session::live::new_id()));
        let project = root.join("project");
        let outside = root.join("operator-tools");
        std::fs::create_dir_all(project.join("tools")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        for script in [project.join("tools/hook.py"), project.join("server.js"), outside.join("hook.py"), outside.join("server.js")] {
            std::fs::write(script, "").unwrap();
        }
        let config = |hook: &str, server: &str, directory: &str| crate::config::from_str_for_test(&format!(
            "[hooks]\n{directory}[hooks.custom.guard]\nevent = \"pre_tool_call\"\ncommand = {hook:?}\n[mcp.servers.local]\ncommand = \"node\"\nargs = [{server:?}]\nauto_connect = false\n"
        ));
        let writable = [project.clone()];
        let named = scripts_agents_can_write(&config(&format!("python3 {}", project.join("tools/hook.py").display()), &project.join("server.js").display().to_string(), ""), &writable);
        assert!(named.iter().any(|said| said.contains("hook `guard`") && said.contains("tools/hook.py")), "{named:?}");
        assert!(named.iter().any(|said| said.contains("server `local`") && said.contains("server.js")), "{named:?}");
        let relative = scripts_agents_can_write(&config("python3 tools/hook.py", "server.js", &format!("working_directory = {:?}\n", project.display().to_string())), &writable);
        assert!(relative.iter().any(|said| said.contains("hook `guard`")), "a script named relative to a working directory inside the project was not named: {relative:?}");
        let quiet = scripts_agents_can_write(&config(&format!("python3 {}", outside.join("hook.py").display()), &outside.join("server.js").display().to_string(), ""), &writable);
        assert!(quiet.is_empty(), "the control failed: scripts outside every writable folder were named: {quiet:?}");
        let bare = scripts_agents_can_write(&config("python3 tools/hook.py", "server.js", ""), &writable);
        assert!(bare.is_empty(), "the control failed: a relative script resolved from / was named: {bare:?}");
        std::os::unix::fs::symlink(outside.join("hook.py"), project.join("tools/link.py")).unwrap();
        let outside_server = outside.join("server.js").display().to_string();
        for (hook, shape) in [
            (format!("sh {}", project.join("tools/link.py").display()), "a link inside the project"),
            (format!("python3 {}", project.join("tools/missing.py").display()), "a script the agent has not written yet"),
        ] {
            let found = scripts_agents_can_write(&config(&hook, &outside_server, ""), &writable);
            assert!(found.iter().any(|said| said.contains("hook `guard`")), "{shape} was not named: {found:?}");
        }
        let shell_command = format!("bash -c '{} --check'", project.join("tools/hook.py").display());
        let shell_config = config(&shell_command, &outside_server, "");
        let shell_display = scripts_agents_can_write(&shell_config, &writable);
        assert!(!shell_display.iter().any(|said| said.starts_with("hook `guard` runs ")), "an unresolved shell body was displayed as an identified script: {shell_display:?}");
        let shell_notices = crate::hooks::runner::hook_faults_in(&shell_config, Some(&project));
        assert!(shell_notices.iter().any(|said| said.contains("hook `guard`") && said.contains("cannot name")), "the actual startup consumer omitted the unresolved loader notice: {shell_notices:?}");
        let started = scripts_agents_can_write(&config("npx some-tool", &outside_server, &format!("working_directory = {:?}\n", project.display().to_string())), &writable);
        assert!(started.iter().any(|said| said.contains("hook `guard` starts in")), "a hook that starts inside the project was not named: {started:?}");
        let argument = scripts_agents_can_write(&config(&format!("python3 {} {}", outside.join("hook.py").display(), project.display()), &outside_server, ""), &writable);
        assert!(argument.is_empty(), "the control failed: a project folder given only as an argument was named: {argument:?}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_confinement_row_names_a_hook_script_inside_a_listed_project() {
        struct Nothing;
        impl Probe for Nothing {
            fn daemon(&self) -> DaemonState { DaemonState::Down }
            fn resolve(&self, _: Option<&str>) -> Reach { Reach::NothingToReach }
            fn system_resolves(&self, _: &str) -> bool { false }
            fn takes_a_connection(&self, _: Option<(&str, u16)>) -> Reach { Reach::NothingToReach }
            fn mcp(&self) -> (usize, usize) { (0, 0) }
        }
        let root = crate::storage::scratch::root().join(format!("doctor-confinement-row-{}-{}", std::process::id(), crate::session::live::new_id()));
        let data = root.join("data");
        let project = root.join("project");
        std::fs::create_dir_all(project.join("tools")).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(project.join("tools/guard.py"), "").unwrap();
        let layout = Layout::at(&data);
        let survey = bare_survey();
        let config = crate::config::from_str_for_test(&format!("[hooks.custom.guard]\nevent = \"pre_tool_call\"\ncommand = \"python3 {}\"\n", project.join("tools/guard.py").display()));
        let row = || configured_server_confinement(&Env { layout: &layout, project_root: Path::new("/"), config: Ok(&config), survey: &survey, probe: &Nothing });
        let unlisted = row();
        assert_eq!(unlisted.status, Status::Green, "the control failed: a hook outside every listed project changed the row: {}", unlisted.current);
        crate::projects::identity::listed_as(&data, &project).unwrap();
        let listed = row();
        assert_eq!(listed.status, Status::Yellow, "{}", listed.current);
        assert!(listed.current.contains("hook `guard`") && listed.current.contains("guard.py"), "{}", listed.current);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_checks_that_are_inventory_rather_than_fault_are_the_ones_named() {
        let inventory: Vec<&str> = CHECKS
            .iter()
            .filter(|c| !c.red_is_a_fault)
            .map(|c| c.name)
            .collect();
        assert_eq!(
            inventory,
            vec![
                "Process running",
                "Disk space",
                "Stores readable",
                "Disk usage",
                "File cabinet drawers",
                "Service unit",
                "Dashboard across restarts",
                "Starts at boot",
                "Release check",
                "Password recovery",
                "Dashboard home address",
                "Dashboard firewall",
                "Connected servers",
                "Configured server confinement",
            ],
            "a check that tells an operator what this machine holds is not a fault \
             to fix, and a check that is a fault must not be admitted here quietly"
        );
    }

    #[test]
    fn the_summary_counts_each_color() {
        let results = vec![
            result("Daemon", "Process running", Status::Green),
            result("Daemon", "Disk space", Status::Yellow),
            result("Sandbox", "Seccomp support", Status::Red),
            result("Network", "DNS resolution", Status::Green),
        ];
        assert_eq!(summary(&results), "2 green, 1 yellow, 1 red.");
    }

    #[test]
    fn an_all_green_run_still_prints_a_summary() {
        let results = vec![result("Daemon", "Process running", Status::Green)];
        assert_eq!(summary(&results), "1 green, 0 yellow, 0 red.");
    }

    #[test]
    fn a_yellow_does_not_fail_the_command_but_a_red_does() {
        let yellow = vec![result("Daemon", "Disk space", Status::Yellow)];
        assert_eq!(exit(&yellow), super::super::Exit::Success);
        let red = vec![result("Sandbox", "Seccomp support", Status::Red)];
        assert_eq!(exit(&red), super::super::Exit::General);
    }

    #[test]
    fn the_rendered_row_carries_the_status_name_and_expectation() {
        let rendered = render(&[result("Daemon", "Process running", Status::Red)]);
        assert!(rendered.contains("RED"));
        assert!(rendered.contains("Process running"));
        assert!(rendered.contains("expected: Running"));
        assert!(rendered.contains("0 green, 0 yellow, 1 red."));
    }

    #[test]
    fn every_row_declares_a_status_a_current_and_a_remedy() {
        for check in CHECKS {
            assert!(!check.green.is_empty(), "green: {}", check.name);
            assert!(!check.yellow.is_empty(), "yellow: {}", check.name);
            assert!(!check.red.is_empty(), "red: {}", check.name);
        }
    }

    use serde_json::Value;

    struct McpProbe(usize, usize);
    impl Probe for McpProbe {
        fn daemon(&self) -> DaemonState {
            DaemonState::Down
        }
        fn resolve(&self, _host: Option<&str>) -> Reach {
            Reach::NothingToReach
        }
        fn takes_a_connection(&self, _backend: Option<(&str, u16)>) -> Reach {
            Reach::NothingToReach
        }
        fn mcp(&self) -> (usize, usize) {
            (self.0, self.1)
        }
    }

    #[test]
    fn the_mcp_row_says_what_doctor_measured_and_not_a_connection_nobody_holds() {
        let dir = crate::storage::scratch::root().join(format!(
            "doctor-mcp-row-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        for (probe, status) in [(McpProbe(1, 1), Status::Green), (McpProbe(2, 1), Status::Yellow)] {
            let env = Env {
                layout: &layout,
                project_root: &dir,
                config: Ok(&readable),
                survey: &survey,
                probe: &probe,
            };
            let said = mcp(&env);
            assert_eq!(said.status, status);
            assert!(
                !said.current.contains(" connected"),
                "the row reports a connection as held when doctor started the server \
                 itself and dropped it before printing: {}",
                said.current
            );
            assert!(
                said.current.starts_with(&format!("{} of {} answered", probe.1, probe.0))
                    && said.current.contains("answered a test start"),
                "the row does not say that doctor made the connection it counts: {}",
                said.current
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_mcp_row_names_no_tool_limit() {
        let dir = crate::storage::scratch::root().join(format!("doctor-mcp-limit-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let survey = bare_survey();
        for (raw, probe, expected) in [("", McpProbe(0, 0), "none configured"), ("[mcp]\ntools_per_server = 256\n", McpProbe(1, 1), "1 of 1 answered"), ("[mcp]\ntools_per_server = 64\n", McpProbe(0, 0), "none configured")] {
            let readable = crate::config::from_str_for_test(raw);
            let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &probe };
            let said = mcp(&env);
            assert!(said.current.contains(expected), "the control: the MCP row did not say what it measured: {}", said.current);
            assert!(!said.current.contains("tool limit") && !said.current.contains("per server"), "the MCP row still names a tool limit: {}", said.current);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_classifier_cache_that_cannot_be_read_is_red_and_one_that_reads_is_green() {
        let dir = crate::storage::scratch::root().join(format!("doctor-cache-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(dir.join("home"));
        let readable = crate::config::from_str_for_test("");
        let survey = bare_survey();
        let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &NoProbe };
        let path = crate::sandbox::classifier::Cache::path(&layout, &dir);
        let unwritten = the_classifier_cache(&env);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{\"entries\":[]}").unwrap();
        let good = the_classifier_cache(&env);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir_all(&path).unwrap();
        let unreadable = the_classifier_cache(&env);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((unwritten.check.category, unwritten.check.name), ("Sandbox", "Classifier cache"));
        assert_eq!(unwritten.status, Status::Green, "a cache not written yet is a fault: {}", unwritten.current);
        assert_eq!(good.status, Status::Green, "the control failed: a readable cache is a fault: {}", good.current);
        assert_eq!(unreadable.status, Status::Red, "a cache that cannot be read is not a fault: {}", unreadable.current);
        assert!(unreadable.current.contains("answers not cached") && unreadable.current.contains(&path.display().to_string()), "{}", unreadable.current);
    }

    struct LiveProbe;
    impl Probe for LiveProbe {
        fn daemon(&self) -> DaemonState {
            DaemonState::Up
        }
        fn resolve(&self, _host: Option<&str>) -> Reach {
            Reach::NothingToReach
        }
        fn takes_a_connection(&self, _backend: Option<(&str, u16)>) -> Reach {
            Reach::NothingToReach
        }
        fn mcp(&self) -> (usize, usize) {
            (0, 0)
        }
    }

    #[test]
    fn a_token_no_agent_answers_is_named_and_one_the_assistant_answers_is_counted() {
        let dir = crate::storage::scratch::root().join(format!("doctor-nobody-answers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let agent = layout.agents().join("house");
        std::fs::create_dir_all(&agent).unwrap();
        std::fs::write(
            agent.join(crate::agents::identity::MANIFEST_FILE),
            "[agent]\nname = \"house\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\nsummary = \"Fine.\"\n[identity]\nrole = \"works\"\npersona = \"It works.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n",
        )
        .unwrap();
        crate::agents::index::install(&layout, "house", crate::storage::perms::Policy::default()).unwrap();
        let survey = bare_survey();
        let alone = crate::config::from_str_for_test("[agent_runtime]\nmulti_agent = true\n[platforms.telegram]\ntoken = \"held\"\n");
        let mistyped = crate::config::from_str_for_test("[agent_runtime]\nmulti_agent = true\nanswers_messages = \"hous\"\n[platforms.telegram]\ntoken = \"held\"\n");
        let answered = crate::config::from_str_for_test("[agent_runtime]\nmulti_agent = true\nanswers_messages = \"house\"\n[platforms.telegram]\ntoken = \"held\"\n");
        let probe = NoProbe;
        let rows: Vec<_> = [&alone, &mistyped, &answered].iter().map(|config| platform_bots(&Env { layout: &layout, project_root: &dir, config: Ok(*config), survey: &survey, probe: &probe })).collect();
        let _ = std::fs::remove_dir_all(&dir);
        for (row, named) in rows[..2].iter().zip(["is unset", "is `hous`, which is not an installed agent"]) {
            assert_eq!(row.status, Status::Yellow, "a token no installed agent answers is reported as fine: {}", row.current);
            assert!(row.current.contains("telegram token is configured, but no installed agent names this bot") && row.current.contains(named), "{}", row.current);
        }
        assert!(rows[2].current.contains("answered by `house`") && !rows[2].current.contains("no installed agent names"), "a bot the household assistant answers is not counted: {}", rows[2].current);
    }

    #[test]
    fn a_platform_a_stopped_daemon_last_saw_down_is_not_a_fault_until_a_daemon_runs() {
        let dir = crate::storage::scratch::root().join(format!("doctor-stale-down-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let agent = layout.agents().join("scout");
        std::fs::create_dir_all(&agent).unwrap();
        std::fs::write(
            agent.join(crate::agents::identity::MANIFEST_FILE),
            "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\nsummary = \"Fine.\"\n[identity]\nrole = \"works\"\npersona = \"It works.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n[platforms]\ntelegram = \"@scout_bot\"\n",
        )
        .unwrap();
        crate::agents::index::install(&layout, "scout", crate::storage::perms::Policy::default()).unwrap();
        crate::agents::index::record_platform_health(&layout, "scout", "telegram", "down: the token was refused", crate::storage::perms::Policy::default()).unwrap();
        let survey = bare_survey();
        let config = crate::config::from_str_for_test("[platforms.telegram]\ntoken = \"held\"\n");
        let stopped = NoProbe;
        let running = LiveProbe;
        let after_stop = platform_bots(&Env { layout: &layout, project_root: &dir, config: Ok(&config), survey: &survey, probe: &stopped });
        let while_running = platform_bots(&Env { layout: &layout, project_root: &dir, config: Ok(&config), survey: &survey, probe: &running });
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(while_running.status, Status::Red, "the control failed: a platform a running daemon reports down is not red: {}", while_running.current);
        assert!(while_running.current.contains("down:"), "{}", while_running.current);
        assert_eq!(after_stop.status, Status::Yellow, "a `down:` the daemon wrote before it stopped reads as a fault with no daemon to be down: {}", after_stop.current);
        assert!(after_stop.current.contains("last known") && after_stop.current.contains("running daemon"), "{}", after_stop.current);
    }

    #[test]
    fn a_daemon_running_another_binary_is_said_and_one_running_this_binary_is_not() {
        let this = PathBuf::from("/home/op/.local/bin/resolute");
        let other = super::another_binary_than_this(Some(PathBuf::from("/home/op/build/target/release/resolute")), Some(this.clone()));
        assert!(other.as_deref().is_some_and(|said| said.contains("/home/op/build/target/release/resolute") && said.contains("resolute daemon restart")), "a daemon running another binary than this one is called running: {other:?}");
        assert_eq!(super::another_binary_than_this(Some(this.clone()), Some(this.clone())), None, "the control failed: a daemon running this very binary is called another");
        assert_eq!(super::another_binary_than_this(None, Some(this)), None);
    }

    #[test]
    fn the_ollama_asked_for_its_models_is_the_one_the_model_is_configured_at() {
        let serving = super::the_ollama_serving;
        assert_eq!(serving("http://127.0.0.1:11435/v1").as_deref(), Some("http://127.0.0.1:11435"), "a model configured on a second Ollama is looked up on another one");
        assert_eq!(serving("http://localhost:11434/v1").as_deref(), Some("http://localhost:11434"), "the control failed: the default Ollama is not asked");
        assert_eq!(serving("http://[::1]:11436/v1").as_deref(), Some("http://[::1]:11436"));
        assert_eq!(serving("http://127.0.0.1/v1").as_deref(), Some("http://127.0.0.1:80"), "a configured address without a port is asked on another port than its own");
        assert_eq!(serving("http://localhost.example.test:11434/v1"), None, "a host whose name begins with localhost is taken for this machine");
        assert_eq!(serving("http://192.0.2.7:11434/v1"), None, "another machine's Ollama is answered for by this one's list");
        assert_eq!(serving("not an address"), None);
        let command = crate::setup::model::OllamaAt(serving("http://127.0.0.1:11435/v1")).ollama_command();
        let bound: Vec<_> = command.get_envs().filter(|(key, _)| *key == "OLLAMA_HOST").map(|(_, value)| value.map(|value| value.to_os_string())).collect();
        assert_eq!(bound, vec![Some(std::ffi::OsString::from("http://127.0.0.1:11435"))], "the list is not bound to the configured Ollama, so whatever OLLAMA_HOST is around decides which one answers");
    }

    struct OllamaProbe(Vec<&'static str>);
    impl Probe for OllamaProbe {
        fn daemon(&self) -> DaemonState {
            DaemonState::Down
        }
        fn resolve(&self, _host: Option<&str>) -> Reach {
            Reach::NothingToReach
        }
        fn takes_a_connection(&self, _backend: Option<(&str, u16)>) -> Reach {
            Reach::Reached
        }
        fn mcp(&self) -> (usize, usize) {
            (0, 0)
        }
        fn models_ollama_lists(&self) -> Option<Vec<String>> {
            Some(self.0.iter().map(|name| name.to_string()).collect())
        }
    }

    #[test]
    fn a_model_ollama_does_not_list_is_red_and_one_it_lists_is_green() {
        let dir = crate::storage::scratch::root().join(format!("doctor-ollama-lists-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let survey = bare_survey();
        let rowed = |id: &str, listed: Vec<&'static str>| {
            let config = crate::config::from_str_for_test(&format!("[model]\nbackend = \"ollama\"\nid = \"{id}\"\n"));
            let probe = OllamaProbe(listed);
            model_configured(&Env { layout: &layout, project_root: &dir, config: Ok(&config), survey: &survey, probe: &probe })
        };
        let missing = rowed("qwen3:8b", vec!["llama3:latest"]);
        let present = rowed("qwen3:8b", vec!["qwen3:8b"]);
        let latest = rowed("qwen3", vec!["qwen3:latest"]);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(missing.status, Status::Red, "a model Ollama does not have is called configured: {}", missing.current);
        assert!(missing.current.contains("ollama pull qwen3:8b"), "{}", missing.current);
        assert_eq!(present.status, Status::Green, "the control failed: {}", present.current);
        assert_eq!(latest.status, Status::Green, "a model named without a tag is not matched to its latest tag: {}", latest.current);
    }

    struct NoProbe;
    impl Probe for NoProbe {
        fn daemon(&self) -> DaemonState {
            DaemonState::Down
        }
        fn resolve(&self, _host: Option<&str>) -> Reach {
            Reach::NothingToReach
        }
        fn takes_a_connection(&self, _backend: Option<(&str, u16)>) -> Reach {
            Reach::NothingToReach
        }
        fn mcp(&self) -> (usize, usize) {
            (0, 0)
        }
    }

    #[test]
    fn a_stale_pidfile_is_distinguished_from_an_absent_one() {
        let root = crate::storage::scratch::root().join(format!("stale-process-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        let probe = Host { layout: &layout, config: None };
        let survey = bare_survey();
        let config = crate::config::from_str_for_test("");
        let env = Env { layout: &layout, project_root: &root, config: Ok(&config), survey: &survey, probe: &probe };
        let absent = daemon_running(&env);
        std::fs::write(layout.pid(), "2147483647\n").unwrap();
        let stale = daemon_running(&env);
        assert_ne!(stale.current, absent.current);
        assert!(stale.current.contains("stale pidfile") && stale.current.contains("resolute daemon start"), "{}", stale.current);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn bare_survey() -> crate::install::requirements::Survey {
        crate::install::requirements::Survey {
            arch: crate::install::requirements::Arch::X86_64,
            ram_bytes: None,
            free_disk_bytes: None,
            cores: 1,
            sse42: Some(true),
            kernel: crate::install::requirements::Kernel {
                release: Some("test".into()),
                user_namespaces: false,
                mount_namespaces: false,
                network_namespaces: false,
                pid_namespaces: false,
                seccomp: false,
            },
        }
    }

    fn task_log(layout: &Layout, session: &str, entries: &[(&str, Vec<(&str, Value)>)]) {
        let mut lines = String::new();
        for (seq, (ty, pairs)) in entries.iter().enumerate() {
            let mut payload = serde_json::Map::new();
            for (key, value) in pairs {
                payload.insert((*key).to_string(), value.clone());
            }
            let ts = crate::events::clock::iso8601(30 + seq.min(9) as i64 * 60);
            lines.push_str(
                &crate::events::Event::new(seq as u64 + 1, ts, session, *ty, payload).to_json(),
            );
            lines.push('\n');
        }
        let log = layout.session_events(session);
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        std::fs::write(&log, lines).unwrap();
    }

    fn assigned_pairs(task: &'static str) -> (&'static str, Vec<(&'static str, Value)>) {
        (
            crate::agents::team::TASK_ASSIGNED_EVENT,
            vec![
                ("task_id", Value::from(task)),
                ("assigner", Value::from("operator")),
                ("assignee", Value::from("scout")),
                ("description", Value::from("Read the filings")),
                ("priority", Value::from("high")),
            ],
        )
    }

    #[test]
    fn doctor_and_setup_grade_the_same_free_disk_the_same_way() {
        let layout = Layout::at("/tmp/resolute-doctor-disk");
        let probe = NoProbe;
        let readable = crate::config::from_str_for_test("");
        for gb in [0u64, 1, 5, 19, 20, 21, 500] {
            let mut survey = bare_survey();
            survey.free_disk_bytes = Some(gb * GB + GB / 2);
            let env = Env {
                layout: &layout,
                project_root: layout.root(),
                config: Ok(&readable),
                survey: &survey,
                probe: &probe,
            };
            let doctor = disk_space(&env);
            let setup = crate::setup::doctor::check_with(&layout, &survey, &Idle, None, None, true, &[]);
            let setup_disk = setup.checks.iter().find(|c| c.name == "disk").unwrap();
            let doctor_red = doctor.status == Status::Red;
            let setup_red = setup_disk.health == crate::setup::doctor::Health::Red;
            assert_eq!(doctor_red, setup_red, "{gb}GB: doctor says {}, setup says {}", doctor.current, setup_disk.detail);
            assert_eq!(doctor_red, gb < 20, "{gb}GB: {}", doctor.current);
            if doctor_red {
                assert!(doctor.current.contains("20GB minimum"), "{}", doctor.current);
                assert_eq!(
                    exit(std::slice::from_ref(&doctor)),
                    super::super::Exit::Success,
                    "a disk under the minimum is warned about and does not fail the command"
                );
            } else {
                assert_eq!(doctor.status, Status::Green, "{}", doctor.current);
            }
        }
    }

    #[test]
    fn a_free_disk_or_ram_that_could_not_be_read_is_not_known_rather_than_zero() {
        let layout = Layout::at("/tmp/resolute-doctor-disk-unread");
        let probe = NoProbe;
        let readable = crate::config::from_str_for_test("");
        let mut survey = bare_survey();
        survey.free_disk_bytes = None;
        survey.ram_bytes = None;
        let env = Env { layout: &layout, project_root: layout.root(), config: Ok(&readable), survey: &survey, probe: &probe };
        let doctor = disk_space(&env);
        let setup = crate::setup::doctor::check_with(&layout, &survey, &Idle, None, None, true, &[]);
        let setup_disk = setup.checks.iter().find(|c| c.name == "disk").unwrap();
        let setup_memory = setup.checks.iter().find(|c| c.name == "memory").unwrap();
        let install: Vec<String> = crate::install::requirements::check(&survey).into_iter().map(|finding| finding.message).collect();
        assert_eq!(doctor.status, Status::Yellow, "doctor graded a disk it could not read: {}", doctor.current);
        assert!(doctor.current.contains("not known") && !doctor.current.contains("0.0GB"), "{}", doctor.current);
        assert_eq!(setup_disk.health, crate::setup::doctor::Health::Yellow, "setup graded a disk it could not read: {}", setup_disk.detail);
        assert!(setup_disk.detail.contains("not known") && !setup_disk.detail.starts_with("0GB"), "{}", setup_disk.detail);
        assert_eq!(setup_memory.health, crate::setup::doctor::Health::Yellow, "{}", setup_memory.detail);
        assert!(install.iter().any(|said| said.contains("RAM") && said.contains("not known")), "the install check said nothing about RAM it could not read: {install:?}");
        assert!(install.iter().any(|said| said.contains("disk") && said.contains("not known")), "the install check said nothing about disk it could not read: {install:?}");
        assert!(!install.iter().any(|said| said.contains(" 0GB")), "the install check read an unknown as zero: {install:?}");
    }

    struct Idle;
    impl crate::setup::doctor::DaemonStatus for Idle {
        fn running(&self) -> bool {
            false
        }
    }

    #[test]
    fn disk_usage_is_reported_for_each_category_the_data_root_holds() {
        let dir = crate::storage::scratch::root().join(format!(
            "doctor-disk-usage-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = Layout::at(&dir);
        for (path, bytes) in [
            (layout.session_events("s_1"), 3000usize),
            (layout.memory().join("p").join("MEMORY.md"), 200),
            (layout.prompts().join("library.db"), 4096),
            (layout.daemon_log(), 1500),
            (layout.root().join("daemon.log.1"), 500),
            (layout.canaries().join("c1").join("state.json"), 10),
            (layout.skills().join("s").join("resolute.toml"), 2048),
        ] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, vec![b'x'; bytes]).unwrap();
        }
        let probe = NoProbe;
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env {
            layout: &layout,
            project_root: &dir,
            config: Ok(&readable),
            survey: &survey,
            probe: &probe,
        };
        let row = disk_usage(&env);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(row.status, Status::Green, "{}", row.current);
        for said in [
            "sessions 2.9KB",
            "memory files 200B",
            "prompt library 4.0KB",
            "daemon logs 2.0KB",
            "canary data 10B",
            "installed packages 2.0KB",
        ] {
            assert!(row.current.contains(said), "disk usage does not say `{said}`: {}", row.current);
        }
    }

    #[test]
    fn a_plugins_directory_that_does_not_read_is_not_reported_as_no_plugins() {
        let dir = crate::storage::scratch::root().join(format!(
            "doctor-plugins-unread-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let probe = NoProbe;
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env {
            layout: &layout,
            project_root: &dir,
            config: Ok(&readable),
            survey: &survey,
            probe: &probe,
        };
        let empty = plugin_confinement(&env);
        std::fs::write(layout.plugins(), "a file where the plugins directory goes").unwrap();
        let unread = plugin_confinement(&env);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(empty.status, Status::Green, "the control: no plugins directory is no plugins: {}", empty.current);
        assert_ne!(
            unread.status,
            Status::Green,
            "a plugins directory that could not be read was reported as nothing to confine: {}",
            unread.current
        );
        assert!(unread.current.contains("cannot be read"), "{}", unread.current);
    }

    #[test]
    fn fix_rebuilds_a_task_index_that_is_missing_or_out_of_step_with_the_session_logs() {
        let dir = crate::storage::scratch::root().join(format!(
            "doctor-task-index-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let probe = NoProbe;
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env {
            layout: &layout,
            project_root: &dir,
            config: Ok(&readable),
            survey: &survey,
            probe: &probe,
        };

        task_log(
            &layout,
            "s_aaaaaaaa",
            &[
                assigned_pairs("t_4a2b3c9d"),
                (
                    crate::agents::team::TASK_COMPLETED_EVENT,
                    vec![
                        ("task_id", Value::from("t_4a2b3c9d")),
                        ("success", Value::from(true)),
                        ("result", Value::from("eleven of them")),
                    ],
                ),
            ],
        );

        let index = layout.tasks().join(crate::agents::tasks::INDEX_FILE);
        assert!(!index.exists(), "the index has not been written yet");
        let missing = task_index(&env);
        assert_eq!(
            missing.status,
            Status::Yellow,
            "a task the session logs hold and the index does not is not green: {}",
            missing.current
        );
        assert_eq!(missing.current, "1 absent, 0 out of step");

        let repairs = apply_fixes(&env, &[missing]);
        assert!(
            repairs
                .iter()
                .any(|r| r.check == "Task index" && r.repaired),
            "the operator route to rebuild the index did not run: {:?}",
            repairs.iter().map(|r| &r.outcome).collect::<Vec<_>>()
        );
        let back = crate::agents::tasks::try_load(&index).expect("the index reads");
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].success, Some(true));
        assert_eq!(task_index(&env).status, Status::Green);

        let mut stale = back;
        stale[0].success = Some(false);
        stale[0].result = Some("nothing".to_string());
        std::fs::write(&index, format!("{}\n", stale[0].to_json())).unwrap();
        let drifted = task_index(&env);
        assert_eq!(
            drifted.status,
            Status::Yellow,
            "an index disagreeing with the log it is a cache of is not green: {}",
            drifted.current
        );
        assert_eq!(drifted.current, "0 absent, 1 out of step");

        let repaired = apply_fixes(&env, &[drifted]);
        assert!(
            repaired
                .iter()
                .any(|r| r.check == "Task index" && r.repaired)
        );
        assert_eq!(
            crate::agents::tasks::try_load(&index).expect("the index reads")[0].success,
            Some(true),
            "the rebuild did not put the session log's answer back"
        );

        let valid = std::fs::read_to_string(&index).unwrap();
        for damaged in [format!("{valid}{{\"task_id\":\"t_"), format!("{valid}not json\n")] {
            std::fs::write(&index, damaged).unwrap();
            let damaged_row = task_index(&env);
            assert_ne!(damaged_row.status, Status::Green);
            let repairs = apply_fixes(&env, &[damaged_row]);
            assert!(repairs.iter().any(|repair| repair.check == "Task index" && repair.repaired), "doctor did not repair the damaged task index: {:?}", repairs.iter().map(|repair| &repair.outcome).collect::<Vec<_>>());
            assert_eq!(crate::agents::tasks::try_load(&index).unwrap()[0].success, Some(true));
            assert_eq!(task_index(&env).status, Status::Green);
        }

        let settled = std::fs::read(&index).unwrap();
        crate::cli::team_cmd::rebuild_the_task_index(&layout).expect("the index rebuilds");
        assert_eq!(
            std::fs::read(&index).unwrap(),
            settled,
            "a rebuild that changes the index it just wrote leaves the check yellow for ever"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_task_index_row_is_green_on_an_index_the_logs_only_restate_differently() {
        let dir = crate::storage::scratch::root().join(format!(
            "doctor-task-order-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let probe = NoProbe;
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env {
            layout: &layout,
            project_root: &dir,
            config: Ok(&readable),
            survey: &survey,
            probe: &probe,
        };

        task_log(
            &layout,
            "s_aaaaaaaa",
            &[assigned_pairs("t_4a2b3c9d"), assigned_pairs("t_7f1e2d5c")],
        );
        crate::cli::team_cmd::rebuild_the_task_index(&layout).expect("the index rebuilds");
        assert_eq!(task_index(&env).status, Status::Green);

        let index = layout.tasks().join(crate::agents::tasks::INDEX_FILE);
        let mut records = crate::agents::tasks::try_load(&index).expect("the index reads");
        assert_eq!(records.len(), 2);
        records.reverse();
        records[0].assigned_ts = crate::events::clock::iso8601(29);
        let body: String = records
            .iter()
            .map(|record| format!("{}\n", record.to_json()))
            .collect();
        std::fs::write(&index, body).unwrap();

        let row = task_index(&env);
        assert_eq!(
            row.status,
            Status::Green,
            "the index is sound: the rows are in a different order from the logs and one \
             carries the stamp the command took rather than the stamp the event took. \
             Reporting either as a fault sends an operator to repair nothing: {}",
            row.current
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_log_stays_red_while_its_readable_tasks_can_be_rebuilt() {
        let dir = crate::storage::scratch::root().join(format!(
            "doctor-task-unreadable-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let probe = NoProbe;
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env {
            layout: &layout,
            project_root: &dir,
            config: Ok(&readable),
            survey: &survey,
            probe: &probe,
        };

        task_log(&layout, "s_aaaaaaaa", &[assigned_pairs("t_4a2b3c9d")]);
        crate::cli::team_cmd::rebuild_the_task_index(&layout).expect("the index rebuilds");
        assert_eq!(task_index(&env).status, Status::Green);
        let index = layout.tasks().join(crate::agents::tasks::INDEX_FILE);
        let before = std::fs::read(&index).unwrap();

        let log = layout.session_events("s_bbbbbbbb");
        std::fs::create_dir_all(&log).unwrap();

        let row = task_index(&env);
        assert_eq!(
            row.status,
            Status::Red,
            "a log the index is derived from that cannot be read is not a yellow: {}",
            row.current
        );
        assert!(
            !row.current.contains('\n'),
            "the row is one cell of a table and this one wraps it: {:?}",
            row.current
        );
        assert!(row.current.contains("s_bbbbbbbb"), "{}", row.current);
        assert!(
            row.current.ends_with("(os error 21)."),
            "the row carries the diagnosis and stops before the instructions, which \
             belong to the repair: {}",
            row.current
        );
        assert_eq!(
            exit(std::slice::from_ref(&row)),
            super::super::Exit::General,
            "an index that cannot be checked passes the health check"
        );

        let repairs = apply_fixes(&env, &[row]);
        assert!(repairs.iter().any(|repair| repair.check == "Task index" && repair.repaired), "readable task records were not rebuilt: {:?}", repairs.iter().map(|repair| &repair.outcome).collect::<Vec<_>>());
        assert_eq!(task_index(&env).status, Status::Red, "rebuilding readable task records falsely repaired the unreadable source log");
        let warning = std::fs::read_to_string(layout.daemon_log()).unwrap();
        assert!(warning.contains("s_bbbbbbbb") && warning.contains("could not be read") && warning.contains("Repair the log"), "the partial rebuild did not disclose the skipped source: {warning}");
        assert_eq!(
            std::fs::read(&index).unwrap(),
            before,
            "rebuilding beside an unreadable log changed the valid carried record"
        );

        std::fs::remove_dir_all(&log).unwrap();
        let sound = layout.session_events("s_aaaaaaaa");
        let body = std::fs::read_to_string(&sound).unwrap();
        std::fs::write(&sound, format!("{body}this line is not an event")).unwrap();
        assert_eq!(
            task_index(&env).status,
            Status::Green,
            "a log whose last line has no newline is a write in flight, not corruption"
        );

        std::fs::write(&sound, format!("{body}this line is not an event\n")).unwrap();
        let corrupt = task_index(&env);
        assert_eq!(
            corrupt.status,
            Status::Red,
            "a line the log-side read drops silently while the index side refuses over \
             the same shape: {}",
            corrupt.current
        );
        assert!(
            corrupt.current.contains("does not read as events"),
            "{}",
            corrupt.current
        );
        std::fs::write(&sound, body).unwrap();
        assert_eq!(task_index(&env).status, Status::Green);

        std::fs::remove_dir_all(layout.sessions()).unwrap();
        std::fs::write(layout.sessions(), b"not a directory").unwrap();
        let unlistable = task_index(&env);
        assert_eq!(unlistable.status, Status::Red, "{}", unlistable.current);
        assert!(
            unlistable.current.matches(". ").count() == 0,
            "the row carries more than the first sentence: {}",
            unlistable.current
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_rebuild_that_cannot_be_written_says_so_and_blames_no_write_it_did_not_attempt() {
        let dir = crate::storage::scratch::root().join(format!(
            "doctor-task-unwritable-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let probe = NoProbe;
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env {
            layout: &layout,
            project_root: &dir,
            config: Ok(&readable),
            survey: &survey,
            probe: &probe,
        };

        task_log(&layout, "s_aaaaaaaa", &[assigned_pairs("t_4a2b3c9d")]);
        let index = layout.tasks().join(crate::agents::tasks::INDEX_FILE);
        let row = task_index(&env);
        assert_eq!(row.status, Status::Yellow);

        std::fs::create_dir_all(layout.tasks()).unwrap();
        std::fs::create_dir(index.with_file_name("tasks.jsonl.lock")).unwrap();
        assert!(
            !crate::storage::lock::exclusive(&index).was_taken(),
            "the lock was taken anyway, so this measures nothing"
        );

        let repairs = apply_fixes(&env, &[row]);
        let outcome = repairs
            .iter()
            .find(|r| r.check == "Task index")
            .map(|r| r.outcome.clone())
            .expect("the task index was offered a repair");
        assert!(!index.exists(), "the index was written without the lock");
        assert!(
            outcome.contains("could not be opened or claimed"),
            "{outcome}"
        );
        assert!(
            outcome.contains("The task index was not rebuilt"),
            "the repair does not say the index survived the attempt: {outcome}"
        );
        assert!(
            !outcome.contains("free space"),
            "the repair blames a write for a failure that was not one: {outcome}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_socket_enabled_without_its_service_is_not_said_to_start_the_daemon_at_boot() {
        struct Enabled(bool);
        impl crate::setup::systemd::SystemdHost for Enabled {
            fn detected(&self) -> bool { true }
            fn binary_path(&self) -> PathBuf { PathBuf::from("/usr/bin/resolute") }
            fn enable(&self, _: &Path, _: &[String], _: bool) -> Result<(), String> { Err("not here".into()) }
            fn starts_at_login(&self, _: &str) -> bool { true }
            fn service_starts_at_login(&self, _: &str) -> bool { self.0 }
            fn linger(&self) -> crate::setup::systemd::Linger { crate::setup::systemd::Linger::On }
        }
        let dir = crate::storage::scratch::root().join(format!("doctor-socket-only-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        let units = dir.join("units");
        std::fs::create_dir_all(&units).unwrap();
        let layout = Layout::at(&home);
        let unit = crate::setup::systemd::unit_name_for(&layout);
        for kind in ["service", "socket"] {
            std::fs::write(units.join(format!("{unit}.{kind}")), "[Unit]\n").unwrap();
        }
        let socket_only = starts_at_boot(&Enabled(false), &units, &layout);
        let both = starts_at_boot(&Enabled(true), &units, &layout);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(socket_only.status, Status::Yellow, "only the socket is enabled and doctor says the daemon starts at boot: {}", socket_only.current);
        assert!(socket_only.current.contains(&format!("not {unit}.service")) && socket_only.current.contains("resolute setup systemd"), "{}", socket_only.current);
        assert!(!socket_only.current.contains("at login and at boot"), "with lingering off nothing starts at boot, and the row says the daemon waits there: {}", socket_only.current);
        assert_eq!((both.status, both.current.as_str()), (Status::Green, crate::setup::systemd::LINGER_ON), "the control failed: an enabled service with lingering on was not called started at boot");
    }

    #[test]
    fn a_daemon_a_packaged_socket_waits_on_is_named_waiting_not_stopped() {
        struct Packaged(PathBuf);
        impl crate::setup::systemd::SystemdHost for Packaged {
            fn detected(&self) -> bool { true }
            fn binary_path(&self) -> PathBuf { PathBuf::from("/usr/bin/resolute") }
            fn enable(&self, _: &Path, _: &[String], _: bool) -> Result<(), String> { Err("not here".into()) }
            fn starts_at_login(&self, _: &str) -> bool { true }
            fn unit_search(&self, unit_dir: &Path) -> Vec<PathBuf> { vec![unit_dir.to_path_buf(), self.0.clone()] }
            fn socket_is_listening(&self, _: &str) -> bool { true }
        }
        let dir = crate::storage::scratch::root().join(format!("doctor-packaged-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        let user_units = dir.join("config/systemd/user");
        let packaged = dir.join("usr/lib/systemd/user");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&user_units).unwrap();
        std::fs::create_dir_all(&packaged).unwrap();
        let layout = Layout::at(&home);
        let unit = crate::setup::systemd::unit_name_for(&layout);
        for kind in ["service", "socket"] {
            std::fs::write(packaged.join(format!("{unit}.{kind}")), "[Unit]\n").unwrap();
        }
        let said = format!("{:?}", down_row(crate::setup::systemd::waiting_unit_on(&Packaged(packaged), &user_units, &layout)));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(said.contains("waiting"), "doctor called a daemon stopped while the packaged socket listens and systemd starts it on the first command: {said}");
        assert!(!format!("{:?}", down_row(None)).contains("waiting"), "the control failed: with nothing waiting the row still says waiting");
    }

    #[test]
    fn fixing_a_daemon_that_was_never_started_names_the_start_command_not_a_running_daemon() {
        let dir = crate::storage::scratch::root().join(format!("doctor-never-started-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let probe = NoProbe;
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &probe };
        let never = down_row(None);
        let repairs = apply_fixes(&env, &[never]);
        let _ = std::fs::remove_dir_all(&dir);
        let outcome = &repairs[0].outcome;
        assert!(!outcome.contains("already running"), "a daemon nobody started was called already running: {outcome}");
        assert!(outcome.contains("resolute daemon start"), "{outcome}");
    }

    #[test]
    fn an_unreadable_configuration_is_not_reported_as_no_model() {
        let dir = crate::storage::scratch::root().join(format!("doctor-model-unreadable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let probe = NoProbe;
        let survey = bare_survey();
        let failure = crate::config::LoadError { diagnostics: crate::config::diag::Diagnostics::default() };
        let row = model_configured(&Env { layout: &layout, project_root: &dir, config: Err(&failure), survey: &survey, probe: &probe });
        let empty = crate::config::from_str_for_test("");
        let none = model_configured(&Env { layout: &layout, project_root: &dir, config: Ok(&empty), survey: &survey, probe: &probe });
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(none.status, Status::Red, "the control failed: an empty configuration with nothing installed is not red: {}", none.current);
        assert_eq!(row.status, Status::Yellow, "a configuration that will not parse is reported as no model, a second red for one fault: {}", row.current);
        assert!(row.current.contains("could not be read") && row.current.contains("resolute config check"), "{}", row.current);
    }

    #[test]
    fn fixing_a_daemon_doctor_cannot_tell_about_does_not_call_it_running() {
        let dir = crate::storage::scratch::root().join(format!("doctor-cannot-tell-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let probe = NoProbe;
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &probe };
        let unknown = row("Daemon", "Process running", Status::Yellow, CANNOT_TELL);
        let repairs = apply_fixes(&env, &[unknown]);
        let _ = std::fs::remove_dir_all(&dir);
        let outcome = &repairs[0].outcome;
        assert!(!outcome.contains("already running"), "a daemon nobody can see was called already running: {outcome}");
        assert!(outcome.contains("daemon state unknown"), "{outcome}");
    }

    #[test]
    fn the_write_probe_never_writes_through_a_link_planted_where_it_used_to_write() {
        let dir = crate::storage::scratch::root().join(format!("doctor-probe-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let precious = dir.join("precious.txt");
        std::fs::write(&precious, b"keep me").unwrap();
        std::os::unix::fs::symlink(&precious, dir.join(".doctor-write-probe")).unwrap();
        let layout = Layout::at(&dir);
        let probe = NoProbe;
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let row = data_dir_writable(&Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &probe });
        let kept = std::fs::read(&precious).unwrap_or_default();
        let left: Vec<String> = std::fs::read_dir(&dir).unwrap().filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(kept, b"keep me", "doctor's write probe wrote through a link planted at its old name and emptied the file it points at");
        assert_eq!(row.status, Status::Green, "the control failed: a writable root was not called writable: {}", row.current);
        assert_eq!(left.len(), 2, "the probe left a file behind: {left:?}");
    }

    #[test]
    fn a_read_only_data_root_is_a_fault_not_a_note() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(format!("doctor-readonly-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let writable_anyway = std::fs::write(dir.join("probe"), b"").is_ok();
        let layout = Layout::at(&dir);
        let probe = NoProbe;
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let row = data_dir_writable(&Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &probe });
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        if writable_anyway {
            eprintln!("stood down: this account writes to a mode 500 directory, so a read-only root cannot be made here");
            return;
        }
        assert_eq!(row.status, Status::Red, "a data root this account cannot write stops every session, and doctor called it a note: {}", row.current);
        assert!(row.current.contains("data_root") && row.current.contains("cannot be written"), "{}", row.current);
    }

    #[test]
    fn sessions_a_dead_daemon_left_in_their_logs_are_not_over_the_limit() {
        let dir = crate::storage::scratch::root().join(format!("doctor-left-sessions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        for id in ["s-left-a", "s-left-b"] {
            task_log(&layout, id, &[("session_start", vec![("project_path", Value::from("/p")), ("model_id", Value::from("m"))])]);
        }
        let survey = bare_survey();
        let probe = NoProbe;
        let one = crate::config::from_str_for_test("[daemon]\nmax_concurrent_sessions = 1\n");
        let said = session_count(&Env { layout: &layout, project_root: &dir, config: Ok(&one), survey: &survey, probe: &probe });
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(probe.daemon(), DaemonState::Down, "the control failed: the probe reports a daemon");
        assert!(said.current.starts_with("2 "), "the control failed: two sessions were not counted: {}", said.current);
        assert_eq!(said.status, Status::Yellow, "two sessions a daemon left non-terminal in their logs, with no daemon running, read as over the limit: {}", said.current);
        assert!(said.current.contains("no daemon running"), "{}", said.current);
    }

    struct UnknownProbe;
    impl Probe for UnknownProbe {
        fn daemon(&self) -> DaemonState {
            DaemonState::CannotTell
        }
        fn resolve(&self, _host: Option<&str>) -> Reach {
            Reach::NothingToReach
        }
        fn takes_a_connection(&self, _backend: Option<(&str, u16)>) -> Reach {
            Reach::NothingToReach
        }
        fn mcp(&self) -> (usize, usize) {
            (0, 0)
        }
    }

    #[test]
    fn sessions_over_the_limit_with_a_daemon_doctor_cannot_see_are_not_said_to_have_no_daemon() {
        let dir = crate::storage::scratch::root().join(format!("doctor-unknown-daemon-sessions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        for id in ["s-held-a", "s-held-b"] {
            task_log(&layout, id, &[("session_start", vec![("project_path", Value::from("/p")), ("model_id", Value::from("m"))])]);
        }
        let survey = bare_survey();
        let probe = UnknownProbe;
        let one = crate::config::from_str_for_test("[daemon]\nmax_concurrent_sessions = 1\n");
        let said = session_count(&Env { layout: &layout, project_root: &dir, config: Ok(&one), survey: &survey, probe: &probe });
        let _ = std::fs::remove_dir_all(&dir);
        assert!(said.current.starts_with("2 "), "the control failed: two sessions were not counted: {}", said.current);
        assert!(
            !said.current.contains("no daemon running"),
            "a daemon whose pidfile could not be read is reported as no daemon running: {}",
            said.current
        );
        assert!(said.current.contains("daemon state unknown"), "{}", said.current);
    }

    struct StartingProbe;
    impl Probe for StartingProbe {
        fn daemon(&self) -> DaemonState {
            DaemonState::Starting
        }
        fn resolve(&self, _host: Option<&str>) -> Reach {
            Reach::NothingToReach
        }
        fn takes_a_connection(&self, _backend: Option<(&str, u16)>) -> Reach {
            Reach::NothingToReach
        }
        fn mcp(&self) -> (usize, usize) {
            (0, 0)
        }
    }

    #[test]
    fn sessions_over_the_limit_while_a_daemon_starts_are_a_fault() {
        let dir = crate::storage::scratch::root().join(format!("doctor-starting-daemon-sessions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        for id in ["s-live-a", "s-live-b"] {
            task_log(&layout, id, &[("session_start", vec![("project_path", Value::from("/p")), ("model_id", Value::from("m"))])]);
        }
        let survey = bare_survey();
        let one = crate::config::from_str_for_test("[daemon]\nmax_concurrent_sessions = 1\n");
        let said = session_count(&Env { layout: &layout, project_root: &dir, config: Ok(&one), survey: &survey, probe: &StartingProbe });
        let _ = std::fs::remove_dir_all(&dir);
        assert!(said.current.starts_with("2 "), "the control failed: two sessions were not counted: {}", said.current);
        assert_eq!(
            said.status,
            Status::Red,
            "two sessions over a limit of one, with a daemon process alive and starting, read as a note: {}",
            said.current
        );
        assert!(!said.current.contains("no daemon running"), "{}", said.current);
        assert_ne!(exit(&[said]), super::super::Exit::Success, "a real over-limit exits 0");
    }

    #[test]
    fn the_process_running_legend_declares_only_what_the_row_can_say() {
        let declared = check("Daemon", "Process running").unwrap();
        let never = down_row(None);
        let unknown = row("Daemon", "Process running", Status::Yellow, CANNOT_TELL);
        assert_eq!(never.status, Status::Yellow, "the control failed: {}", never.current);
        assert_eq!(unknown.status, Status::Yellow, "the control failed: {}", unknown.current);
        assert_eq!(declared.red, "N/A", "the legend declares a red no state of the row renders: {}", declared.red);
        assert!(
            declared.yellow.contains("not started") && declared.yellow.contains("cannot tell"),
            "the legend's yellow does not name the not-started and cannot-tell rows it renders: {}",
            declared.yellow
        );
    }

    #[test]
    fn fixing_the_service_unit_on_a_host_without_a_user_manager_points_at_nothing_that_writes_nothing() {
        let dir = crate::storage::scratch::root().join(format!("doctor-fix-no-user-manager-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let probe = NoProbe;
        let survey = bare_survey();
        let failure = crate::config::LoadError { diagnostics: crate::config::diag::Diagnostics::default() };
        let env = Env { layout: &layout, project_root: &dir, config: Err(&failure), survey: &survey, probe: &probe };
        let unmanaged = row("Daemon", "Service unit", Status::Yellow, NO_USER_MANAGER);
        let missing = row("Daemon", "Service unit", Status::Yellow, "no systemd user unit. Write one: resolute setup systemd");
        let repairs = apply_fixes(&env, &[unmanaged, missing]);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(repairs[1].outcome.contains("resolute setup systemd"), "the control failed: {}", repairs[1].outcome);
        assert!(!repairs[0].outcome.contains("resolute setup systemd") && repairs[0].outcome.contains("not fixable by doctor"), "a host with no user manager was sent to the command that writes nothing there: {}", repairs[0].outcome);
    }

    #[test]
    fn fixing_a_model_row_a_broken_configuration_hid_names_the_configuration_not_model_setup() {
        let dir = crate::storage::scratch::root().join(format!("doctor-fix-model-unread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let probe = NoProbe;
        let survey = bare_survey();
        let failure = crate::config::LoadError { diagnostics: crate::config::diag::Diagnostics::default() };
        let env = Env { layout: &layout, project_root: &dir, config: Err(&failure), survey: &survey, probe: &probe };
        let unknown = model_configured(&env);
        let repairs = apply_fixes(&env, std::slice::from_ref(&unknown));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(unknown.status, Status::Yellow, "the control failed: {}", unknown.current);
        let outcome = &repairs[0].outcome;
        assert!(
            !outcome.contains("resolute setup model"),
            "--fix sends a configuration that does not load to model setup, which cannot read it either: {outcome}"
        );
        assert!(outcome.contains("resolute config check"), "{outcome}");
    }

    #[test]
    fn a_daemon_that_was_never_started_is_not_a_red_row() {
        let never = down_row(None);
        assert_eq!(never.status, Status::Yellow, "a fresh install's first doctor reads a daemon nobody started yet as a fault: {}", never.current);
        assert!(never.current.contains("resolute run") && never.current.contains("resolute daemon start"), "{}", never.current);
    }

    #[test]
    fn a_store_newer_than_this_binary_is_named_by_doctor_and_none_is_created_to_look() {
        let dir = crate::storage::scratch::root().join(format!("doctor-newer-store-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = Layout::at(dir.join("home"));
        let roots = crate::storage::stores::Roots::under_home(&layout);
        let fresh = crate::daemon::stores_that_do_not_read(&roots);
        let made = roots.get(crate::storage::stores::Store::Schedule).exists();
        let automations = roots.get(crate::storage::stores::Store::Automations);
        std::fs::create_dir_all(automations).unwrap();
        let db = rusqlite::Connection::open(automations.join(crate::storage::stores::AUTOMATIONS_FILE)).unwrap();
        db.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL); INSERT INTO schema_version (version) VALUES (99);").unwrap();
        drop(db);
        let said = crate::daemon::stores_that_do_not_read(&roots);
        let version = rusqlite::Connection::open(automations.join(crate::storage::stores::AUTOMATIONS_FILE)).unwrap().query_row("SELECT version FROM schema_version", [], |row| row.get::<_, i64>(0)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(fresh.is_empty() && !made, "the control failed: a home with no stores was reported, or a store was made to look: {fresh:?}");
        assert!(said.len() == 1 && said[0].contains("Automation store schema v99") && said[0].contains("holds out automations"), "doctor does not name the store the daemon holds out: {said:?}");
        assert_eq!(version, 99, "doctor changed the store it looked at");
    }

    #[test]
    fn stores_made_by_their_own_openers_read_clean_closed_and_held_open() {
        let dir = crate::storage::scratch::root().join(format!("doctor-wal-stores-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = Layout::at(dir.join("home"));
        let roots = crate::storage::stores::Roots::under_home(&layout);
        roots.ensure().unwrap();
        let policy = crate::storage::perms::Policy::default();
        drop(crate::storage::prompts::Library::open(&layout, policy).unwrap());
        drop(crate::storage::automations::Automations::at(roots.get(crate::storage::stores::Store::Automations), policy).unwrap());
        drop(crate::storage::schedule::Schedule::at(roots.get(crate::storage::stores::Store::Schedule), policy).unwrap());
        let wal = |store: crate::storage::stores::Store, file: &str| {
            rusqlite::Connection::open(roots.get(store).join(file)).unwrap().query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0)).unwrap()
        };
        let modes = [
            wal(crate::storage::stores::Store::Prompts, crate::storage::stores::PROMPTS_FILE),
            wal(crate::storage::stores::Store::Automations, crate::storage::stores::AUTOMATIONS_FILE),
            wal(crate::storage::stores::Store::Schedule, crate::storage::stores::SCHEDULE_FILE),
        ];
        let closed = crate::daemon::stores_that_do_not_read(&roots);
        let held = (
            crate::storage::prompts::Library::open(&layout, policy).unwrap(),
            crate::storage::automations::Automations::at(roots.get(crate::storage::stores::Store::Automations), policy).unwrap(),
            crate::storage::schedule::Schedule::at(roots.get(crate::storage::stores::Store::Schedule), policy).unwrap(),
        );
        let held_open = crate::daemon::stores_that_do_not_read(&roots);
        drop(held);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(modes.iter().all(|mode| mode.eq_ignore_ascii_case("wal")), "the control failed: the openers did not make write-ahead-logged stores: {modes:?}");
        assert!(closed.is_empty(), "healthy stores their own openers made were read as held out once closed: {closed:?}");
        assert!(held_open.is_empty(), "healthy stores their own openers made were read as held out while held open: {held_open:?}");
    }

    #[test]
    fn a_store_that_does_not_open_is_named_by_doctor_not_read_as_green() {
        let dir = crate::storage::scratch::root().join(format!("doctor-unreadable-store-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = Layout::at(dir.join("home"));
        let roots = crate::storage::stores::Roots::under_home(&layout);
        let schedule = roots.get(crate::storage::stores::Store::Schedule);
        std::fs::create_dir_all(schedule).unwrap();
        std::fs::write(schedule.join(crate::storage::stores::SCHEDULE_FILE), "this is not a database").unwrap();
        let said = crate::daemon::stores_that_do_not_read(&roots);
        let kept = std::fs::read_to_string(schedule.join(crate::storage::stores::SCHEDULE_FILE)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(
            said.len() == 1 && said[0].contains("Schedule store") && said[0].contains("cannot be read") && said[0].contains("the calendar and its reminders"),
            "a schedule the daemon cannot open was not named by doctor: {said:?}"
        );
        assert_eq!(kept, "this is not a database", "doctor changed the file it looked at");
    }

    #[test]
    fn the_unit_setup_writes_for_a_home_of_its_own_is_the_unit_doctor_looks_for() {
        let dir = crate::storage::scratch::root().join(format!("doctor-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("elsewhere-home");
        let config_home = dir.join("config");
        std::fs::create_dir_all(&home).unwrap();
        let layout = Layout::at(&home);
        let unit = crate::setup::systemd::unit_name_for(&layout);
        assert_ne!(unit, "resolute", "the control failed: a home of its own was given the default unit name");
        std::fs::create_dir_all(config_home.join("systemd/user")).unwrap();
        std::fs::write(config_home.join("systemd/user").join(format!("{unit}.service")), "[Service]\nExecStart=/bin/true daemon start\n").unwrap();
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &NoProbe };
        let said = format!("{:?}", service_unit_under(&env, Some(config_home), true));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!said.contains("no systemd user unit"), "doctor looked for the default unit and told the operator to write the one setup already wrote: {said}");
    }

    #[test]
    fn a_unit_with_a_system_call_filter_names_the_setting_and_the_repair() {
        let measured = std::time::Instant::now();
        let dir = crate::storage::scratch::root().join(format!("doctor-unit-filter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = Layout::at(dir.join("home"));
        let config_home = dir.join("config");
        let units = config_home.join("systemd/user");
        std::fs::create_dir_all(&units).unwrap();
        let unit = units.join(format!("{}.service", crate::setup::systemd::unit_name_for(&layout)));
        let binary = std::env::current_exe().unwrap();
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &NoProbe };
        for (settings, active) in [
            ("NoNewPrivileges=true", None),
            ("# RestrictSUIDSGID=true\nRestrictSUIDSGID=false", None),
            ("RestrictSUIDSGID=true", Some("RestrictSUIDSGID")),
            ("SystemCallFilter=~openat2", Some("SystemCallFilter")),
            ("RestrictAddressFamilies=AF_UNIX AF_INET", Some("RestrictAddressFamilies")),
            ("RestrictSUIDSGID=true\nRestrictSUIDSGID=no", None),
            ("SystemCallFilter=~openat2\nSystemCallFilter=", None),
            ("[Unit]\nRestrictSUIDSGID=true", None),
            ("RestrictSUIDSGID = yes", Some("RestrictSUIDSGID")),
            ("RestrictNamespaces=user", Some("RestrictNamespaces")),
            ("LockPersonality=1", None),
            ("RestrictSUIDSGID=TRUE", Some("RestrictSUIDSGID")),
            ("RestrictSUIDSGID=true\nRestrictSUIDSGID=invalid", Some("RestrictSUIDSGID")),
            ("RestrictSUIDSGID=\\\n# continued value\ntrue", Some("RestrictSUIDSGID")),
            ("DynamicUser=yes", None),
            ("RestrictRealtime=yes", None),
            ("MemoryDenyWriteExecute=yes", None),
            ("ProtectKernelTunables=yes", None),
            ("ProtectKernelModules=yes", None),
            ("ProtectKernelLogs=yes", None),
            ("ProtectClock=yes", None),
            ("PrivateDevices=yes", None),
            ("ProtectHostname=private", None),
            ("SystemCallLog=openat2", None),
            ("SystemCallArchitectures=native", None),
        ] {
            std::fs::write(&unit, format!("[Service]\nExecStart=\"{}\" daemon start\n{settings}\n", binary.display())).unwrap();
            let result = service_unit_under(&env, Some(config_home.clone()), true);
            match active {
                None => assert_eq!(result.status, Status::Green, "the control failed: {settings}: {result:?}"),
                Some(setting) => {
                    assert_eq!(result.status, Status::Yellow, "{settings}: a unit filter was called healthy: {result:?}");
                    assert!(result.current.contains(setting) && result.current.contains("resolute setup systemd") && result.current.contains(&unit.display().to_string()), "{result:?}");
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
        println!("measured unit-file filters and disabled/reset/comment/section controls through the Service unit row in {:?}", measured.elapsed());
    }

    #[test]
    fn a_filter_in_a_unit_dropin_names_the_file_and_its_repair() {
        let dir = crate::storage::scratch::root().join(format!("doctor-unit-dropin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = Layout::at(dir.join("home"));
        let config_home = dir.join("config");
        let units = config_home.join("systemd/user");
        std::fs::create_dir_all(&units).unwrap();
        let name = format!("{}.service", crate::setup::systemd::unit_name_for(&layout));
        std::fs::write(units.join(&name), format!("[Service]\nExecStart=\"{}\" daemon start\n", std::env::current_exe().unwrap().display())).unwrap();
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &NoProbe };
        assert_eq!(service_unit_under(&env, Some(config_home.clone()), true).status, Status::Green, "the control failed: the unit without a filter was not healthy");
        let dropin = units.join(format!("{name}.d/override.conf"));
        std::fs::create_dir_all(dropin.parent().unwrap()).unwrap();
        std::fs::write(&dropin, "[Service]\nRestrictSUIDSGID=true\n").unwrap();
        let result = service_unit_under(&env, Some(config_home), true);
        let repairs = apply_fixes(&env, std::slice::from_ref(&result));
        std::fs::remove_dir_all(dir).unwrap();
        assert!(repairs.iter().all(|repair| !repair.repaired && !repair.outcome.contains("resolute setup systemd")), "doctor --fix offered a main-file rewrite for a drop-in");
        assert_eq!(result.status, Status::Yellow, "a drop-in that blocks openat2 was called healthy: {result:?}");
        assert!(result.current.contains(&dropin.display().to_string()) && result.current.contains("RestrictSUIDSGID") && result.current.contains("systemctl --user daemon-reload") && result.current.contains("resolute daemon restart"), "{result:?}");
        assert!(!result.current.contains("Fix: resolute setup systemd"), "a rewrite that leaves the drop-in was offered as its repair: {result:?}");
    }

    #[test]
    fn hardening_that_leaves_tool_namespaces_available_stays_green() {
        let dir = crate::storage::scratch::root().join(format!("doctor-unit-safe-hardening-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = Layout::at(dir.join("home"));
        let config_home = dir.join("config");
        let units = config_home.join("systemd/user");
        std::fs::create_dir_all(&units).unwrap();
        let name = format!("{}.service", crate::setup::systemd::unit_name_for(&layout));
        std::fs::write(units.join(name), format!("[Service]\nExecStart=\"{}\" daemon start\nSystemCallArchitectures=native\nLockPersonality=yes\nRestrictRealtime=yes\nProtectClock=yes\n", std::env::current_exe().unwrap().display())).unwrap();
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &NoProbe };
        let result = service_unit_under(&env, Some(config_home), true);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(result.status, Status::Green, "hardening unrelated to tool namespaces was called broken: {result:?}");
    }

    #[test]
    fn a_unit_that_cannot_keep_the_dashboard_listener_across_a_restart_is_yellow() {
        let dir = crate::storage::scratch::root().join(format!("doctor-carry-{}", crate::session::live::new_id()));
        let roots = vec![dir.join("units")];
        std::fs::create_dir_all(&roots[0]).unwrap();
        let layout = Layout::at(dir.join("home"));
        let name = format!("{}.service", crate::setup::systemd::unit_name_for(&layout));
        let unit = |settings: &str| std::fs::write(roots[0].join(&name), format!("[Service]\nExecStart=/bin/true daemon start\n{settings}\n")).unwrap();
        let status = || dashboard_across_restarts_in_search(&layout, &roots, true);
        unit("");
        let older = status();
        assert_eq!(older.status, Status::Yellow, "a unit written before the fd store was called able to keep the dashboard port: {older:?}");
        assert!(older.current.contains("resolute setup systemd") && older.current.contains("frees the dashboard port"), "the row does not say what it means or how to fix it: {older:?}");
        unit(include_str!("../../packaging/systemd/resolute.service").split("[Service]").nth(1).unwrap());
        assert_eq!(status().status, Status::Green, "the control failed: the shipped unit was called unable to keep the dashboard port: {:?}", status());
        unit("FileDescriptorStoreMax=4");
        assert_eq!(status().status, Status::Green, "FileDescriptorStoreMax alone, which implies NotifyAccess=main, was called unable");
        assert!(older.current.contains("lacks FileDescriptorStoreMax above 0,") && !older.current.contains("NotifyAccess"), "a unit missing only FileDescriptorStoreMax was told it also lacks NotifyAccess: {older:?}");
        unit("FileDescriptorStoreMax=4\nNotifyAccess=none");
        let shut = status();
        assert_eq!(shut.status, Status::Yellow, "NotifyAccess=none, which shuts the store, was missed");
        assert!(shut.current.contains("lacks NotifyAccess=main,") && !shut.current.contains("FileDescriptorStoreMax"), "a unit missing only NotifyAccess=main was told it also lacks FileDescriptorStoreMax: {shut:?}");
        unit("FileDescriptorStoreMax=0\nNotifyAccess=none");
        assert!(status().current.contains("lacks FileDescriptorStoreMax above 0 and NotifyAccess=main,"), "a unit missing both settings was not told both: {:?}", status());
        unit("FileDescriptorStoreMax=4\nNotifyAccess=main");
        let dropin = roots[0].join(format!("{name}.d/override.conf"));
        std::fs::create_dir_all(dropin.parent().unwrap()).unwrap();
        std::fs::write(&dropin, "[Service]\nFileDescriptorStoreMax=\n").unwrap();
        assert_eq!(status().status, Status::Yellow, "a drop-in that resets FileDescriptorStoreMax was missed");
        std::fs::write(&dropin, "[Service]\nFileDescriptorStoreMax=0\n").unwrap();
        assert_eq!(status().status, Status::Yellow, "a drop-in that sets FileDescriptorStoreMax=0 was missed");
        assert_eq!(dashboard_across_restarts_in_search(&layout, &roots, false).status, Status::Green, "a host without systemd was told to rewrite a unit");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unit_dropins_follow_search_precedence_specificity_and_resets() {
        let measured = std::time::Instant::now();
        let dir = crate::storage::scratch::root().join(format!("doctor-unit-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let roots: Vec<_> = (0..14).map(|at| dir.join(format!("search-{at}"))).collect();
        let layout = Layout::at(dir.join("home"));
        let name = format!("{}.service", crate::setup::systemd::unit_name_for(&layout));
        std::fs::create_dir_all(&roots[0]).unwrap();
        std::fs::write(roots[0].join(&name), format!("[Service]\nExecStart=\"{}\" daemon start\n", std::env::current_exe().unwrap().display())).unwrap();
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &NoProbe };
        for root in &roots {
            let path = root.join(format!("{name}.d/override.conf"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "[Service]\nRestrictSUIDSGID=true\n").unwrap();
            let result = service_unit_in_search(&env, &roots, true);
            assert_eq!(result.status, Status::Yellow, "a search directory was skipped: {result:?}");
            assert!(result.current.contains(&path.display().to_string()), "{result:?}");
            std::fs::remove_file(path).unwrap();
        }
        let write = |root: usize, subdir: &str, file: &str, text: &str| {
            let path = roots[root].join(subdir).join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            path
        };
        let low = write(13, &format!("{name}.d"), "10-filter.conf", "[Service]\nRestrictSUIDSGID=true\n");
        let high = write(0, &format!("{name}.d"), "10-filter.conf", "[Service]\nRestrictSUIDSGID=false\n");
        assert_eq!(service_unit_in_search(&env, &roots, true).status, Status::Green, "the higher priority copy did not replace the lower one");
        std::fs::remove_file(high).unwrap();
        let reset = write(13, &format!("{name}.d"), "20-reset.conf", "[Service]\nRestrictSUIDSGID=no\n");
        assert_eq!(service_unit_in_search(&env, &roots, true).status, Status::Green, "different names were not sorted across search paths");
        std::fs::remove_file(reset).unwrap();
        std::fs::remove_file(low).unwrap();
        let type_file = write(0, "service.d", "shared.conf", "[Service]\nRestrictSUIDSGID=true\n");
        let specific = write(13, &format!("{name}.d"), "shared.conf", "[Service]\nRestrictSUIDSGID=no\n");
        assert_eq!(service_unit_in_search(&env, &roots, true).status, Status::Green, "the type-wide drop-in overrode a unit-specific copy");
        std::fs::remove_file(specific).unwrap();
        assert_eq!(service_unit_in_search(&env, &roots, true).status, Status::Yellow, "a type-wide filter was missed");
        let prefix = write(0, "resolute-.service.d", "shared.conf", "[Service]\nRestrictSUIDSGID=false\n");
        assert_eq!(service_unit_in_search(&env, &roots, true).status, Status::Green, "the dash-prefix drop-in was missed");
        std::fs::remove_file(prefix).unwrap();
        #[cfg(unix)] {
            let mask = roots[0].join(format!("{name}.d/shared.conf"));
            std::fs::create_dir_all(mask.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink("/dev/null", &mask).unwrap();
            assert_eq!(service_unit_in_search(&env, &roots, true).status, Status::Green, "a masked drop-in was read");
        }
        std::fs::remove_file(type_file).unwrap();
        for (main, extra) in [
            ("SystemCallFilter=~mount", "SystemCallFilter=~mount"),
            ("RestrictNamespaces=~net", "RestrictNamespaces=~net"),
            ("RestrictAddressFamilies=~AF_NETLINK", "RestrictAddressFamilies=~AF_NETLINK"),
            ("RestrictSUIDSGID=true", "RestrictSUIDSGID=true"),
            ("SystemCallFilter=~unshare", "SystemCallFilter=mount"),
            ("RestrictNamespaces=user", "RestrictNamespaces=mnt"),
            ("RestrictAddressFamilies=~AF_NETLINK", "RestrictAddressFamilies=AF_UNIX"),
        ] {
            std::fs::write(roots[0].join(&name), format!("[Service]\nExecStart=\"{}\" daemon start\n{main}\n", std::env::current_exe().unwrap().display())).unwrap();
            let repeated = write(13, &format!("{name}.d"), "repeat.conf", &format!("[Service]\n{extra}\n"));
            let result = service_unit_in_search(&env, &roots, true);
            assert_eq!(result.status, Status::Yellow, "{main}; {extra}: {result:?}");
            assert!(result.current.contains(&repeated.display().to_string()) && result.current.contains("systemctl --user daemon-reload") && !result.current.contains("Fix: resolute setup systemd"), "a rewrite left the restriction in its drop-in: {result:?}");
        }
        std::fs::write(roots[0].join(&name), format!("[Service]\nExecStart=\"{}\" daemon start\nRestrictSUIDSGID=true\n", std::env::current_exe().unwrap().display())).unwrap();
        write(13, &format!("{name}.d"), "repeat.conf", "[Service]\nLockPersonality=yes\n");
        let result = service_unit_in_search(&env, &roots, true);
        assert!(result.current.contains("Fix: resolute setup systemd"), "an unrelated drop-in hid the main-unit repair: {result:?}");
        std::fs::remove_dir_all(dir).unwrap();
        println!("measured fourteen unit search directories, duplicate names, lexical order, resets, type/prefix precedence, masks and repairs for retained filters in {:?}", measured.elapsed());
    }

    #[test]
    fn unit_filters_check_required_calls_namespaces_and_netlink() {
        let measured = std::time::Instant::now();
        let groups = system_call_groups("@calls\n    openat2\n    @nested\n@nested\n    mount_setattr\n    unshare\n    mount\n");
        let mut count = 0;
        for (settings, blocked) in [
            ("SystemCallFilter=~getpid", false),
            ("SystemCallFilter=openat2 mount_setattr unshare mount", false),
            ("SystemCallFilter=openat2 mount_setattr unshare", true),
            ("SystemCallFilter=~mount_setattr", true),
            ("SystemCallFilter=~unshare\nSystemCallFilter=unshare", false),
            ("SystemCallFilter=@calls", false),
            ("SystemCallFilter=~@nested", true),
            ("SystemCallFilter=~@nested\nSystemCallFilter=", false),
            ("RestrictNamespaces=~~user", false),
            ("SystemCallFilter=~~openat2", false),
            ("RestrictAddressFamilies=~~AF_NETLINK", false),
            ("RestrictNamespaces=~uts cgroup", false),
            ("RestrictNamespaces=user mnt pid ipc net", false),
            ("RestrictNamespaces=user mnt pid ipc", true),
            ("RestrictNamespaces=~user", true),
            ("RestrictNamespaces=yes\nRestrictNamespaces=no", false),
            ("RestrictNamespaces=user\nRestrictNamespaces=mnt pid ipc net", false),
            ("RestrictNamespaces=no\nRestrictNamespaces=~net", true),
            ("RestrictSUIDSGID=true\nRestrictSUIDSGID=", true),
            ("RestrictNamespaces=yes\nRestrictNamespaces=", false),
            ("RestrictAddressFamilies=AF_UNIX AF_INET AF_NETLINK", false),
            ("RestrictAddressFamilies=~AF_NETLINK", true),
            ("RestrictAddressFamilies=~AF_INET", false),
            ("RestrictAddressFamilies=none", true),
            ("RestrictAddressFamilies=none\nRestrictAddressFamilies=~AF_INET", false),
            ("RestrictAddressFamilies=AF_UNIX\nRestrictAddressFamilies=AF_NETLINK", false),
            ("RestrictAddressFamilies=~AF_NETLINK\nRestrictAddressFamilies=AF_NETLINK", false),
            ("RestrictAddressFamilies=AF_UNIX\nRestrictAddressFamilies=", false),
        ] {
            let files = vec![(PathBuf::from("main.service"), format!("[Service]\n{settings}\n"))];
            assert_eq!(!unit_blocking_filters(&files, &groups).is_empty(), blocked, "{settings}");
            count += 1;
        }
        let files = vec![(PathBuf::from("main.service"), "[Service]\nSystemCallFilter=~mount openat2\n".into()), (PathBuf::from("repair.conf"), "[Service]\nSystemCallFilter=openat2\n".into())];
        assert_eq!(unit_blocking_filters(&files, &groups), vec![("SystemCallFilter".into(), PathBuf::from("main.service"))], "a harmless later setting stole the blocking setting's origin");
        println!("measured {count} effective filter configurations, nested groups and blocking origins in {:?}", measured.elapsed());
    }

    #[test]
    fn a_higher_root_prefix_dropin_overrides_a_lower_root_unit_dropin() {
        let measured = std::time::Instant::now();
        let dir = crate::storage::scratch::root().join(format!("doctor-prefix-priority-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let roots = vec![dir.join("high"), dir.join("low")];
        let layout = Layout::at(dir.join("home"));
        let name = format!("{}.service", crate::setup::systemd::unit_name_for(&layout));
        let prefix = roots[0].join("resolute-.service.d/50-same.conf");
        let specific = roots[1].join(format!("{name}.d/50-same.conf"));
        std::fs::create_dir_all(prefix.parent().unwrap()).unwrap();
        std::fs::create_dir_all(specific.parent().unwrap()).unwrap();
        std::fs::write(roots[0].join(&name), format!("[Service]\nExecStart=\"{}\" daemon start\n", std::env::current_exe().unwrap().display())).unwrap();
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &NoProbe };
        std::fs::write(&prefix, "[Service]\nRestrictSUIDSGID=yes\n").unwrap();
        std::fs::write(&specific, "[Service]\nRestrictSUIDSGID=no\n").unwrap();
        let restricted = service_unit_in_search(&env, &roots, true);
        std::fs::write(&prefix, "[Service]\nRestrictSUIDSGID=no\n").unwrap();
        std::fs::write(&specific, "[Service]\nRestrictSUIDSGID=yes\n").unwrap();
        let cleared = service_unit_in_search(&env, &roots, true);
        std::fs::remove_file(&prefix).unwrap();
        let fallback = service_unit_in_search(&env, &roots, true);
        std::fs::remove_dir_all(dir).unwrap();
        println!("measured prefix/root priority and removal control in {:?}: restricted={:?}, cleared={:?}, fallback={:?}", measured.elapsed(), restricted.status, cleared.status, fallback.status);
        assert_eq!(fallback.status, Status::Yellow, "the control failed: the lower-root unit drop-in was not read");
        assert_eq!((restricted.status, cleared.status), (Status::Yellow, Status::Green), "root priority was lost between prefix and unit directories");
    }

    #[test]
    fn namespace_lists_naming_time_keep_their_tool_namespace_restrictions() {
        let measured = std::time::Instant::now();
        let groups = Default::default();
        let settings = [("time", true), ("~user time", true), ("~cgroup ipc mnt net pid time user uts", true), ("~time", false), ("bogus", false)];
        let results: Vec<_> = settings.iter().map(|(value, _)| {
            let files = vec![(PathBuf::from("/unit"), format!("[Service]\nRestrictNamespaces={value}\n"))];
            unit_blocking_filters(&files, &groups)
        }).collect();
        println!("measured time namespace lists and allowed/unknown controls in {:?}: {results:?}", measured.elapsed());
        assert!(results[3].is_empty() && results[4].is_empty(), "the controls failed: denying only time or naming an unknown namespace was flagged");
        for ((value, blocked), result) in settings.iter().zip(results) {
            assert_eq!(!result.is_empty(), *blocked, "RestrictNamespaces={value} did not retain systemd's meaning");
            assert!(result.iter().all(|(key, _)| key == "RestrictNamespaces"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_dropin_link_leaves_the_unit_reading_unchanged() {
        let measured = std::time::Instant::now();
        let dir = crate::storage::scratch::root().join(format!("doctor-dangling-dropin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let roots = vec![dir.join("units")];
        let layout = Layout::at(dir.join("home"));
        let name = format!("{}.service", crate::setup::systemd::unit_name_for(&layout));
        std::fs::create_dir_all(&roots[0]).unwrap();
        std::fs::write(roots[0].join(&name), format!("[Service]\nExecStart=\"{}\" daemon start\n", std::env::current_exe().unwrap().display())).unwrap();
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &NoProbe };
        let control = service_unit_in_search(&env, &roots, true);
        let dangling = roots[0].join(format!("{name}.d/30-dangling.conf"));
        std::fs::create_dir_all(dangling.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("missing", &dangling).unwrap();
        let result = service_unit_in_search(&env, &roots, true);
        std::fs::remove_dir_all(dir).unwrap();
        println!("measured dangling drop-in link with a live unit control in {:?}: control={:?}, dangling={:?}", measured.elapsed(), control.status, result.status);
        assert_eq!(control.status, Status::Green, "the control failed: the unit was not healthy before its dangling link");
        assert_eq!(result.status, Status::Green, "a drop-in link systemd skips made the unit unknown: {result:?}");
    }

    #[test]
    fn a_host_without_a_systemd_user_manager_is_not_told_setup_writes_a_unit() {
        let dir = crate::storage::scratch::root().join(format!("doctor-unit-no-manager-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let config_home = dir.join("config");
        std::fs::create_dir_all(&config_home).unwrap();
        let layout = Layout::at(dir.join("home"));
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &NoProbe };
        let said = format!("{:?}", service_unit_under(&env, Some(config_home.clone()), false));
        let control = format!("{:?}", service_unit_under(&env, Some(config_home), true));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(control.contains("Write one: resolute setup systemd"), "the control failed: a host with systemd was not offered the unit: {control}");
        assert!(!said.contains("Write one"), "a host without a systemd user manager was told `resolute setup systemd` writes a unit: {said}");
        assert!(said.contains("resolute daemon start"), "a host without a systemd user manager was not told how to run the daemon: {said}");
    }

    #[test]
    fn a_unit_that_starts_a_binary_in_a_folder_with_a_space_names_that_binary() {
        let dir = crate::storage::scratch::root().join(format!("doctor-unit-space-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let installed = dir.join("home dir/.local/bin/resolute");
        std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
        std::fs::write(&installed, "#!/bin/sh\n").unwrap();
        let layout = Layout::at(dir.join("home"));
        let unit = crate::setup::systemd::unit_name_for(&layout);
        let config_home = dir.join("config");
        std::fs::create_dir_all(config_home.join("systemd/user")).unwrap();
        std::fs::write(
            config_home.join("systemd/user").join(format!("{unit}.service")),
            format!("[Service]\nExecStart=\"{}\" daemon start\n", installed.display()),
        )
        .unwrap();
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &NoProbe };
        let said = format!("{:?}", service_unit_under(&env, Some(config_home), true));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(
            said.contains(&installed.display().to_string()) && !said.contains("which is not there"),
            "a unit setup wrote for a binary under a folder with a space is read as starting a binary that is not there: {said}"
        );
    }

    #[test]
    fn a_listed_provider_without_its_own_address_is_reached_where_the_list_says() {
        let dir = crate::storage::scratch::root().join(format!("doctor-listed-{}", std::process::id()));
        let layout = Layout::at(&dir);
        let survey = bare_survey();
        let endpoint = |text: &str| {
            let readable = crate::config::from_str_for_test(text);
            let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &NoProbe };
            backend_endpoint(&env)
        };
        assert_eq!(endpoint("[model]\nbackend = \"openai\"\nid = \"gpt\"\n"), Some(("api.openai.com".into(), 443)), "a provider setup chose from the list was reported as no backend configured");
        assert_eq!(endpoint("[model]\nbackend = \"ollama\"\nid = \"qwen\"\n"), Some(("localhost".into(), 11434)));
        assert_eq!(endpoint("[model]\nbackend = \"ollama\"\nid = \"qwen\"\nbase_url = \"http://gpu-box:11434/v1\"\n"), Some(("gpu-box".into(), 11434)), "the control: an address written in the configuration still wins");
        assert_eq!(endpoint(""), None, "the control: with no model there is nothing to reach");
    }

    #[test]
    fn fix_never_writes_an_empty_index_over_one_that_holds_bytes_it_cannot_read() {
        let dir = crate::storage::scratch::root().join(format!(
            "doctor-memory-fix-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let probe = NoProbe;
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &probe };
        let path = crate::memory::index_path(&layout, &dir.display().to_string());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let held = b"# Memory\n- [notes](notes.md) caf\xe9 and twelve weeks of entries\n".to_vec();
        std::fs::write(&path, &held).unwrap();
        let row = memory_index(&env);
        let repairs = apply_fixes(&env, &[row]);
        let after = std::fs::read(&path).unwrap_or_default();
        std::fs::remove_file(&path).unwrap();
        let missing = memory_index(&env);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(after, held, "doctor --fix replaced an index it could not read: {:?}", repairs.iter().map(|r| &r.outcome).collect::<Vec<_>>());
        assert!(repairs.iter().all(|r| !r.repaired), "{:?}", repairs.iter().map(|r| &r.outcome).collect::<Vec<_>>());
        assert_eq!(missing.status, Status::Green, "the control: an index not written yet is the normal state of a project: {}", missing.current);
    }

    #[test]
    fn namespaces_the_probe_could_not_read_are_not_known_rather_than_none() {
        let measured = row("Sandbox", "Namespace support", Status::Red, "none available");
        let unread = namespaces_known(
            measured.clone(),
            crate::sandbox::Degradation::Unavailable,
            Some("/proc/self/ns/user could not be examined (Permission denied)".to_string()),
        );
        let read = namespaces_known(measured.clone(), crate::sandbox::Degradation::Unavailable, None);
        assert_eq!(read, measured, "the control failed: a probe that read every entry changed the row");
        assert_eq!(unread.status, Status::Yellow, "namespaces the probe could not read are called absent: {}", unread.current);
        assert!(
            unread.current.contains("not known") && unread.current.contains("Permission denied") && !unread.current.contains("none available"),
            "{}",
            unread.current
        );
        let full = row("Sandbox", "Namespace support", Status::Green, "held");
        assert_eq!(
            namespaces_known(full.clone(), crate::sandbox::Degradation::Full, Some("x".to_string())),
            full,
            "a sandbox that entered its namespaces is not made unknown by a /proc entry it did not need"
        );
    }

    #[test]
    fn a_corrupt_memory_index_says_what_the_operator_does_about_it() {
        let dir = crate::storage::scratch::root().join(format!("doctor-memory-corrupt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let probe = NoProbe;
        let survey = bare_survey();
        let readable = crate::config::from_str_for_test("");
        let env = Env { layout: &layout, project_root: &dir, config: Ok(&readable), survey: &survey, probe: &probe };
        let path = crate::memory::index_path(&layout, &dir.display().to_string());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"# Memory\n- [notes](notes.md) caf\xe9\n").unwrap();
        let said = memory_index(&env);
        let repairs = apply_fixes(&env, std::slice::from_ref(&said));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(said.status, Status::Red, "the control failed: {}", said.current);
        assert!(
            said.current.contains("not text") && said.current.contains("move it aside"),
            "a corrupt index is reported with no repair the operator can make: {}",
            said.current
        );
        assert!(repairs.iter().all(|repair| !repair.repaired), "{:?}", repairs.iter().map(|r| &r.outcome).collect::<Vec<_>>());
    }

    #[test]
    fn fix_never_removes_an_unknown_config_key() {
        let config = check("Daemon", "Config valid").unwrap();
        assert!(
            matches!(fix(config), Fixable::Suggest(_)),
            "an unknown config key is ignored, not removed; doctor must suggest, not claim an \
             automatic fix that rewrites the operator's config file"
        );
    }

    #[test]
    fn every_command_doctor_suggests_is_one_the_binary_routes() {
        let mut checked = 0;
        for check in CHECKS {
            let Fixable::Suggest(command) = check.fixable else {
                continue;
            };
            let rest = command.strip_prefix("resolute ").unwrap_or_else(|| {
                panic!(
                    "doctor offers `{command}` as something to run, and it is not a \
                     command this binary answers. `Suggest` is for a command; advice \
                     belongs in the row's own sentence, with `Fixable::No`."
                )
            });
            let mut words = rest.split_whitespace();
            let verb = words.next().unwrap_or_default();
            assert!(
                crate::cli::known_command(verb),
                "doctor suggests `{command}` and nothing routes `{verb}`"
            );
            if let Some(sub) = words.next()
                && !crate::cli::subcommands(verb).is_empty()
            {
                assert!(
                    crate::cli::subcommands(verb).contains(&sub),
                    "doctor suggests `{command}` and `{verb}` does not take `{sub}`"
                );
            }
            checked += 1;
        }
        assert!(checked > 0, "no suggestions were checked at all");
    }

    #[test]
    fn over_the_session_limit_the_fix_is_to_end_one() {
        let sessions = check("Daemon", "Session count").unwrap();
        assert_eq!(
            fix(sessions),
            Fixable::No,
            "doctor offers a bare `resolute end`, which is a usage error without the \
             id of the session to end"
        );
        assert!(NEVER_AUTO_CLEANS.contains("--fix never cleans sessions"));

        let dir = crate::storage::scratch::root().join(format!(
            "doctor-session-limit-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        task_log(
            &layout,
            "s-busy",
            &[("session_start", vec![("project_path", Value::from("/p")), ("model_id", Value::from("m"))])],
        );
        let survey = bare_survey();
        let probe = NoProbe;
        let at_the_limit =
            crate::config::from_str_for_test("[daemon]\nmax_concurrent_sessions = 1\n");
        let env = Env {
            layout: &layout,
            project_root: &dir,
            config: Ok(&at_the_limit),
            survey: &survey,
            probe: &probe,
        };
        let said = session_count(&env);
        assert_eq!(said.status, Status::Yellow, "{}", said.current);
        assert!(
            said.current.contains("`resolute end <id>`")
                && said.current.contains("`resolute sessions`"),
            "a session count at its limit does not say how to end one: {}",
            said.current
        );
        assert!(crate::cli::known_command("end") && crate::cli::known_command("sessions"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_session_count_is_out_of_the_sessions_the_daemon_admits() {
        let dir = crate::storage::scratch::root().join(format!(
            "doctor-count-admits-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let survey = bare_survey();
        let probe = NoProbe;
        let said = |text: &str| {
            let config = crate::config::from_str_for_test(text);
            let env = Env { layout: &layout, project_root: &dir, config: Ok(&config), survey: &survey, probe: &probe };
            session_count(&env).current
        };
        let roomy = said("[daemon]\nmax_concurrent_sessions = 3\n");
        let by_memory = said("[daemon]\ntotal_memory_budget_mb = 1024\n");
        let defaults = said("");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(roomy.contains("of 3"), "the control failed: the configured ceiling is not the count's: {roomy}");
        assert!(
            by_memory.contains("of 2"),
            "a daemon whose memory budget admits two sessions is reported out of its configured ten: {by_memory}"
        );
        assert!(defaults.contains("of 8"), "the defaults admit eight sessions and the count says otherwise: {defaults}");
    }

    #[test]
    fn a_session_whose_log_cannot_be_read_is_not_left_out_of_the_count() {
        let dir = crate::storage::scratch::root().join(format!(
            "doctor-count-unread-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        task_log(
            &layout,
            "s-busy",
            &[("session_start", vec![("project_path", Value::from("/p")), ("model_id", Value::from("m"))])],
        );
        let survey = bare_survey();
        let probe = NoProbe;
        let roomy = crate::config::from_str_for_test("[daemon]\nmax_concurrent_sessions = 10\n");
        let env = Env {
            layout: &layout,
            project_root: &dir,
            config: Ok(&roomy),
            survey: &survey,
            probe: &probe,
        };
        let before = session_count(&env);
        std::fs::create_dir_all(layout.session_events("s-hidden")).unwrap();
        let after = session_count(&env);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(before.status, Status::Green, "the control: one session of ten is green: {}", before.current);
        assert_ne!(after.status, Status::Green, "a session count that could not read a session called itself green: {}", after.current);
        assert!(
            after.current.contains("s-hidden") && after.current.contains("could not be read"),
            "the count left out a session it could not read and said nothing: {}",
            after.current
        );
    }

    #[test]
    fn a_model_repair_preserves_its_addable_values_and_names_what_is_lost() {
        let dir = crate::storage::scratch::root().join(format!("model-repair-{}", crate::session::live::new_id()));
        let layout = Layout::at(&dir);
        let body = "[model]\nid = \"custom/model\"\nname = \"Chosen user's model\"\ndescription = \"A user's description\"\nbackend = \"openai_compat\"\nlicense_class = \"\"\n[connection]\nconfig_key = \"custom\"\n[context]\nwindow = 4096\n[capabilities]\ninstruction_tier = \"low\"\n[sampling]\ntemperature = 0.3\n[fallback]\nchain = [\"other/model\"]\n";
        let manifest = crate::gateway::manifest::parse("stored-model", body).unwrap().0;
        crate::gateway::store::write(&layout.models(), &manifest).unwrap();
        let config = crate::config::from_str_for_test("[providers.custom]\nbase_url = \"http://127.0.0.1:1/v1\"\n");
        let survey = bare_survey();
        let env = Env { layout: &layout, project_root: &dir, config: Ok(&config), survey: &survey, probe: &NoProbe };
        let said = license_class(&env);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(said.status, Status::Yellow, "{}", said.current);
        for expected in ["--name 'Chosen user'\\''s model'", "--description 'A user'\\''s description'", "--window 4096", "--instruction-tier low"] {
            assert!(said.current.contains(expected), "the repair drops {expected}: {}", said.current);
        }
        assert!(said.current.contains("fallback") && said.current.contains("sampling") && said.current.contains("not preserved"), "the repair silently drops settings its add command cannot carry: {}", said.current);
    }

    #[test]
    fn an_unassigned_license_class_names_a_command_that_assigns_one() {
        let dir = crate::storage::scratch::root().join(format!(
            "doctor-license-row-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let survey = bare_survey();
        let probe = NoProbe;
        let unclassed = crate::config::from_str_for_test("[model]\nid = \"probe/model\"\n");
        let env = Env {
            layout: &layout,
            project_root: &dir,
            config: Ok(&unclassed),
            survey: &survey,
            probe: &probe,
        };
        let said = license_class(&env);
        assert_eq!(said.status, Status::Yellow, "{}", said.current);
        assert!(
            said.current.contains("`resolute config set model.license_class <class>`")
                && crate::cli::subcommands("config").contains(&"set")
                && crate::config::schema::is_declared("model.license_class"),
            "an unassigned class names no command that assigns one: {}",
            said.current
        );
        for class in ["own", "permissive-reviewed", "restricted", "proprietary"] {
            assert!(
                crate::events::LicenseClass::parse(class).is_some()
                    && said.current.contains(&format!("`{class}`")),
                "the row does not name `{class}` among the classes it takes: {}",
                said.current
            );
        }
        assert_eq!(fix(check("Model", "License class").unwrap()), Fixable::No);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fix_only_suggests_configuring_a_model() {
        let model = check("Model", "Model configured").unwrap();
        assert_eq!(
            fix(model),
            Fixable::Suggest("resolute setup model"),
            "--fix suggests a command that writes a manifest and leaves `[model]` unset, \
             while the row itself names the one that configures it"
        );
    }

    #[test]
    fn the_things_doctor_cannot_fix_are_not_marked_fixable() {
        for (category, name) in [
            ("Sandbox", "Namespace support"),
            ("Network", "DNS resolution"),
            ("Daemon", "Disk space"),
        ] {
            assert_eq!(fix(check(category, name).unwrap()), Fixable::No, "{name}");
        }
        assert_eq!(CANNOT_FIX.len(), 4);
    }

    #[test]
    fn the_support_bundle_carries_the_six_fields_with_secrets_redacted() {
        assert_eq!(SUPPORT_BUNDLE_FIELDS.len(), 6);
        assert!(
            SUPPORT_BUNDLE_FIELDS
                .iter()
                .any(|f| f.contains("secrets redacted"))
        );
        assert_eq!(SUPPORT_BUNDLE_LOG_LINES, 100);
        assert!(BUNDLE_IS_SHAREABLE.contains("redacted"));
    }

    #[test]
    fn every_declared_bundle_field_is_a_key_the_bundle_really_carries() {
        const AS_JSON: &[(&str, &str)] = &[
            ("daemon version", "daemon_version"),
            ("OS", "os"),
            ("kernel version", "kernel_version"),
            ("config (secrets redacted)", "config"),
            ("check results", "checks"),
            ("last 100 log lines", "log_tail"),
        ];
        for field in SUPPORT_BUNDLE_FIELDS {
            assert!(
                AS_JSON.iter().any(|(named, _)| named == field),
                "`{field}` is declared and this test does not know its JSON key"
            );
        }

        let dir = crate::storage::scratch::root().join(format!(
            "doctor-bundle-fields-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = crate::config::from_str_for_test("");
        let layout = Layout::at(&dir);
        struct Nothing;
        impl Probe for Nothing {
            fn daemon(&self) -> DaemonState {
                DaemonState::Down
            }
            fn resolve(&self, _host: Option<&str>) -> Reach {
                Reach::NothingToReach
            }
            fn takes_a_connection(&self, _backend: Option<(&str, u16)>) -> Reach {
                Reach::NothingToReach
            }
            fn mcp(&self) -> (usize, usize) {
                (0, 0)
            }
        }
        let survey = crate::install::requirements::Survey {
            arch: crate::install::requirements::Arch::X86_64,
            ram_bytes: None,
            free_disk_bytes: None,
            cores: 1,
            sse42: Some(true),
            kernel: crate::install::requirements::Kernel {
                release: Some("test".into()),
                user_namespaces: false,
                mount_namespaces: false,
                network_namespaces: false,
                pid_namespaces: false,
                seccomp: false,
            },
        };
        let probe = Nothing;
        let env = Env {
            layout: &layout,
            project_root: &dir,
            config: Ok(&config),
            survey: &survey,
            probe: &probe,
        };

        let built = bundle(&env, &[]);
        let object = built.as_object().expect("the bundle is a JSON object");
        for (field, key) in AS_JSON {
            assert!(
                object.contains_key(*key),
                "the report declares `{field}` and the bundle has no `{key}`: {built}"
            );
        }
        assert!(!object.contains_key("no_such_bundle_field"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_configured_key_is_not_in_the_bundle_and_the_config_is() {
        let dir = crate::storage::scratch::root().join(format!(
            "doctor-bundle-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let held = dir.join("operator-config");
        std::fs::create_dir_all(&held).unwrap();
        std::fs::write(
            held.join("config.toml"),
            "[model]\nbackend = \"custom\"\nid = \"a/b\"\n\
             api_key = \"tk-doctor-bundle-must-not-print-this\"\n",
        )
        .unwrap();
        let nowhere = dir.join("nothing-here");
        let config = crate::config::load(&crate::config::load::Paths {
            system_dir: nowhere.clone(),
            user_dir: held,
            project_dir: nowhere,
        })
        .expect("the fixture config must parse");
        let layout = Layout::at(&dir);
        struct Nothing;
        impl Probe for Nothing {
            fn daemon(&self) -> DaemonState {
                DaemonState::Down
            }
            fn resolve(&self, _host: Option<&str>) -> Reach {
                Reach::NothingToReach
            }
            fn takes_a_connection(&self, _backend: Option<(&str, u16)>) -> Reach {
                Reach::NothingToReach
            }
            fn mcp(&self) -> (usize, usize) {
                (0, 0)
            }
        }
        let survey = crate::install::requirements::Survey {
            arch: crate::install::requirements::Arch::X86_64,
            ram_bytes: None,
            free_disk_bytes: None,
            cores: 1,
            sse42: Some(true),
            kernel: crate::install::requirements::Kernel {
                release: Some("test".into()),
                user_namespaces: false,
                mount_namespaces: false,
                network_namespaces: false,
                pid_namespaces: false,
                seccomp: false,
            },
        };
        let probe = Nothing;
        let env = Env {
            layout: &layout,
            project_root: &dir,
            config: Ok(&config),
            survey: &survey,
            probe: &probe,
        };

        let text = bundle(&env, &[]).to_string();
        assert!(
            !text.contains("tk-doctor-bundle-must-not-print-this"),
            "the operator's API key is in the bundle they were told to attach \
             to a bug report:\n{text}"
        );
        assert!(
            text.contains("a/b"),
            "the config is not in the bundle at all, so the assertion above \
             proves nothing:\n{text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod memory_ceiling_tests {
    #[test]
    fn a_daemon_that_did_not_answer_is_not_called_older_than_this_cli() {
        let unanswered = super::what_the_daemon_said_of_its_cgroup(Err("the reply did not arrive within 2s".into())).unwrap_err();
        let unread = super::what_the_daemon_said_of_its_cgroup(Ok(serde_json::json!({ "tool_cgroups": { "enforced": "sideways" } }))).unwrap_err();
        let older = super::what_the_daemon_said_of_its_cgroup(Ok(serde_json::json!({ "state": "running" }))).unwrap_err();
        let answered = super::what_the_daemon_said_of_its_cgroup(Ok(serde_json::json!({ "tool_cgroups": { "enforced": "full" } })));
        assert!(!unanswered.contains("older than this") && unanswered.contains("did not answer (the reply did not arrive within 2s)"), "{unanswered}");
        assert!(!unread.contains("older than this") && unread.contains("does not read"), "{unread}");
        assert!(older.contains("older than this"), "the control failed: a daemon that answered without the key is not named as older: {older}");
        assert!(matches!(answered, Ok(crate::sandbox::cgroup::Status::Full)), "the control failed: {answered:?}");
    }

    #[test]
    fn the_memory_row_distinguishes_missing_memory_from_other_controllers() {
        use crate::sandbox::cgroup::Status;
        for status in [Status::Full, Status::Partial(vec!["cpu", "pids"])] {
            let row = super::tool_memory_ceiling(status, &super::Measured::ByTheDaemon);
            assert_eq!(row.status, super::Status::Green);
            assert!(row.current.contains("memory controller delegated"));
        }
        for status in [Status::Partial(vec!["memory"]), Status::Unavailable("no writable delegation")] {
            let row = super::tool_memory_ceiling(status, &super::Measured::ByTheDaemon);
            assert_eq!(row.status, super::Status::Yellow);
            assert!(row.current.contains("memory cap NOT enforced"));
            assert!(row.current.contains("tools can exceed their memory limit"));
        }
    }
}

#[cfg(test)]
mod tool_cgroup_tests {
    use super::*;
    use std::io::{BufRead, Write};
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Answering(DaemonState);

    impl Probe for Answering {
        fn daemon(&self) -> DaemonState {
            self.0
        }
        fn resolve(&self, _host: Option<&str>) -> Reach {
            Reach::NothingToReach
        }
        fn takes_a_connection(&self, _backend: Option<(&str, u16)>) -> Reach {
            Reach::NothingToReach
        }
        fn mcp(&self) -> (usize, usize) {
            (0, 0)
        }
    }

    struct Rows {
        limits: Result_,
        memory: Result_,
        asked: usize,
    }

    fn rows_with(name: &str, state: DaemonState, said: Option<serde_json::Value>) -> Rows {
        let dir = crate::storage::scratch::root().join(format!("cg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let listener = std::os::unix::net::UnixListener::bind(layout.socket()).unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let server = std::thread::spawn(move || {
            let mut asked = 0;
            while !stopping.load(Ordering::SeqCst) {
                let Ok((stream, _)) = listener.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                let mut line = String::new();
                if std::io::BufReader::new(&stream).read_line(&mut line).is_err() {
                    continue;
                }
                if !line.contains("daemon.status") {
                    continue;
                }
                asked += 1;
                let mut data = serde_json::json!({"state": "running", "warnings": []});
                if let Some(said) = &said {
                    data["tool_cgroups"] = said.clone();
                }
                let reply = serde_json::json!({"type": "reply", "data": data});
                let _ = (&stream).write_all(format!("{reply}\n").as_bytes());
            }
            asked
        });
        let survey = crate::install::requirements::Survey {
            arch: crate::install::requirements::Arch::X86_64,
            ram_bytes: None,
            free_disk_bytes: None,
            cores: 1,
            sse42: Some(true),
            kernel: crate::install::requirements::Kernel {
                release: Some("test".into()),
                user_namespaces: false,
                mount_namespaces: false,
                network_namespaces: false,
                pid_namespaces: false,
                seccomp: false,
            },
        };
        let readable = crate::config::from_str_for_test("");
        let probe = Answering(state);
        let rows = sandbox(&Env {
            layout: &layout,
            project_root: &dir,
            config: Ok(&readable),
            survey: &survey,
            probe: &probe,
        });
        stop.store(true, Ordering::SeqCst);
        let asked = server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let named = |name: &str| {
            rows.iter()
                .find(|found| found.check.name == name)
                .cloned()
                .unwrap_or_else(|| panic!("the sandbox section has no {name} row"))
        };
        Rows { limits: named("Resource limits"), memory: named("Tool memory cap"), asked }
    }

    fn the_opposite_of_this_shell() -> (serde_json::Value, Status, Status) {
        match crate::sandbox::cgroup::status() {
            crate::sandbox::cgroup::Status::Full => (
                serde_json::json!({"enforced": "none", "why": "no writable cgroup with delegated controllers (the host delegates none to this user)"}),
                Status::Yellow,
                Status::Yellow,
            ),
            _ => (serde_json::json!({"enforced": "full"}), Status::Green, Status::Green),
        }
    }

    #[test]
    fn the_resource_rows_report_the_running_daemons_cgroup_when_it_differs_from_this_shells() {
        let (said, limits, memory) = the_opposite_of_this_shell();
        let rows = rows_with("differs", DaemonState::Up, Some(said));
        assert_eq!(rows.limits.status, limits, "Resource limits reported this shell, not the daemon: {}", rows.limits.current);
        assert_eq!(rows.memory.status, memory, "Tool memory cap reported this shell, not the daemon: {}", rows.memory.current);
        assert_eq!(rows.asked, 1, "the doctor did not ask the running daemon once: {}", rows.limits.current);
        for row in [&rows.limits, &rows.memory] {
            assert!(!row.current.contains("this shell"), "a daemon's answer was called this shell's: {}", row.current);
        }
        if limits == Status::Green {
            assert_eq!(rows.limits.current, "cpu, memory and pids ceilings enforced (cgroups v2)");
            assert!(rows.memory.current.contains("memory controller delegated"), "{}", rows.memory.current);
        } else {
            assert!(rows.limits.current.contains("not enforced (no writable cgroup"), "{}", rows.limits.current);
            assert!(rows.memory.current.contains("memory cap NOT enforced"), "{}", rows.memory.current);
        }
    }

    #[test]
    fn the_resource_rows_agree_with_the_daemon_when_this_shell_has_the_same() {
        let here = crate::sandbox::cgroup::status();
        let said = match &here {
            crate::sandbox::cgroup::Status::Full => serde_json::json!({"enforced": "full"}),
            crate::sandbox::cgroup::Status::Partial(missing) => serde_json::json!({"enforced": "partial", "missing": missing}),
            crate::sandbox::cgroup::Status::Unavailable(why) => serde_json::json!({"enforced": "none", "why": why}),
        };
        let rows = rows_with("agrees", DaemonState::Up, Some(said));
        let expected = if here == crate::sandbox::cgroup::Status::Full { Status::Green } else { Status::Yellow };
        assert_eq!(rows.asked, 1, "the doctor did not ask the running daemon once: {}", rows.limits.current);
        assert_eq!(rows.limits.status, expected, "{}", rows.limits.current);
        assert!(!rows.limits.current.contains("this shell"), "{}", rows.limits.current);
    }

    #[test]
    fn with_no_daemon_the_resource_rows_say_they_measured_this_shell_and_how_to_read_the_daemon() {
        let rows = rows_with("down", DaemonState::Down, None);
        assert_eq!(rows.asked, 0, "the doctor asked a daemon the probe calls down");
        let here = if crate::sandbox::cgroup::status() == crate::sandbox::cgroup::Status::Full { Status::Green } else { Status::Yellow };
        assert_eq!(rows.limits.status, here, "{}", rows.limits.current);
        for row in [&rows.limits, &rows.memory] {
            assert!(row.current.contains("this shell"), "the row did not say what it measured: {}", row.current);
            assert!(row.current.contains("resolute daemon start"), "the row did not say how to read the daemon: {}", row.current);
            assert!(row.current.contains(&format!("user@{}.service", std::os::unix::fs::MetadataExt::uid(&std::fs::metadata("/proc/self").unwrap()))), "{}", row.current);
        }
    }

    #[test]
    fn a_daemon_that_does_not_say_leaves_the_rows_on_this_shell_and_says_so() {
        let rows = rows_with("silent", DaemonState::Up, None);
        assert_eq!(rows.asked, 1, "the doctor did not ask the running daemon: {}", rows.limits.current);
        for row in [&rows.limits, &rows.memory] {
            assert!(row.current.contains("this shell"), "{}", row.current);
            assert!(row.current.contains("resolute daemon stop"), "the row did not say how to make the daemon answer: {}", row.current);
        }
    }
}

#[cfg(test)]
mod a_system_resolver_command_control {
    use super::Probe;

    struct Root(std::path::PathBuf);

    impl Drop for Root {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn doctor_judges_a_relative_credential_file_argument_where_the_process_will_start() {
        let trusted = crate::storage::scratch::root().join(format!("doctor-launch-folder-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&trusted).unwrap();
        std::fs::write(trusted.join("guard_token_material"), "trusted-directory value").unwrap();
        let folder = |key: &str| format!("{key} = {:?}\n", trusted.display().to_string());
        let configured = |hooks_folder: &str, server_folder: &str| crate::config::from_str_for_test(&format!(
            "[hooks]\n{hooks_folder}[hooks.custom]\nreader = {{ event = \"pre_tool_call\", command = \"python3 reader.py token=./guard_token_material\" }}\n[mcp.servers.reader]\ncommand = \"python3\"\nargs = [\"server.py\", \"token=./guard_token_material\"]\n{server_folder}"
        ));
        let at_the_root = super::process_argument_faults(&configured("", ""));
        let in_the_folder = super::process_argument_faults(&configured(&folder("working_directory"), &folder("working_directory")));
        let _ = std::fs::remove_dir_all(&trusted);
        assert!(at_the_root.iter().any(|fault| fault.contains("Hook `reader`")) && at_the_root.iter().any(|fault| fault.contains("MCP server `reader`")), "the control failed: a relative credential-file argument launched at `/` was not reported: {at_the_root:#?}");
        assert!(in_the_folder.is_empty(), "doctor said a hook or server whose credential file exists in its working_directory will be refused, while the launch judges it there and starts it: {in_the_folder:#?}");
    }

    #[test]
    fn a_backend_resolved_only_by_the_system_has_a_live_getent_control() {
        let free = crate::sandbox::disk::free_bytes(std::path::Path::new("/tmp")).ok();
        if !free.is_some_and(|bytes| bytes >= 21u64 * 1024 * 1024 * 1024 / 2) {
            let why = "10.5 GiB of shared scratch could not be established; the operator frees scratch space or repairs filesystem access and retries";
            super::lookup_enforcement::stood_down("the production getent control", Some(why), "cargo test --lib a_backend_resolved_only_by_the_system -- --nocapture on a host with 10.5 GiB free scratch");
            return;
        }
        let root = Root(crate::storage::scratch::root().join(format!("doctor-nss-control-{}", crate::session::live::new_id())));
        std::fs::create_dir_all(&root.0).unwrap();
        let layout = crate::storage::Layout::at(&root.0);
        let _held = crate::storage::Layout::hold_for_this_thread(layout.root());
        let host = super::Host { layout: &layout, config: None };
        assert!(host.system_resolves("localhost"), "the system lookup did not read a live localhost answer from getent");
    }
}

#[cfg(test)]
mod system_resolver_answers {
    #[test]
    fn a_system_answer_requires_an_address_from_an_absolute_getent() {
        let paths = std::cell::RefCell::new(Vec::new());
        assert!(super::system_resolves_from("backend.example.test", &|program, host| {
            assert_eq!(host, "backend.example.test");
            paths.borrow_mut().push(program.to_path_buf());
            (program == std::path::Path::new("/bin/getent")).then(|| b"127.0.0.9 backend.example.test\n".to_vec())
        }));
        assert_eq!(*paths.borrow(), vec![std::path::PathBuf::from("/usr/bin/getent"), std::path::PathBuf::from("/bin/getent")]);
        for bytes in [b"".as_slice(), b"not-an-address backend.example.test\n", b"lookup failed\n"] {
            assert!(!super::system_resolves_from("backend.example.test", &|_, _| Some(bytes.to_vec())));
        }
        assert!(!super::system_resolves_from("backend.example.test", &|_, _| None));
        assert!(super::system_resolves_from("backend.example.test", &|_, _| Some(b"::1 backend.example.test\n".to_vec())));
    }
}

#[cfg(test)]
mod evidence_namespace_answer_tests {
    #[test]
    fn the_namespace_answer_names_the_atomic_layer_or_its_missing_measure() {
        let measured = std::time::Instant::now();
        for abi in [0, 1, 2] {
            let said = super::namespace_detail(crate::sandbox::Degradation::Full, abi);
            assert!(said.contains("scan") && said.contains("without atomic") && said.contains("Landlock ABI 3"), "missing namespace Evidence limitation at ABI {abi}: {said}");
            assert!(said.contains("administrator") && said.contains("kernel"), "missing repair owner or action: {said}");
        }
        for abi in [3, 4, 5, 6] {
            let said = super::namespace_detail(crate::sandbox::Degradation::Full, abi);
            assert!(said.contains("Landlock") && said.contains("write-file") && said.contains("session /tmp") && said.contains("project") && said.contains("granted folders"), "missing layered namespace policy at ABI {abi}: {said}");
            assert!(said.contains("after the scan") && !said.contains("unavailable"), "the supported layer was not distinguished from the missing control: {said}");
        }
        eprintln!("measured doctor namespace ABI disclosure matrix in {:?}", measured.elapsed());
    }
}

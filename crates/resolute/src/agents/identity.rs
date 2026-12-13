use toml_edit::{Document, Item};

use super::access::{Access, MemoryGrant};
use super::schedule::{Schedule, ScheduleError};
use crate::skills::manifest::{Bundle, Triggers};

pub const MANIFEST_FILE: &str = crate::contribution::FILE;

pub const MAX_NAME_CHARS: usize = 64;

pub const DEFAULT_MAX_CONCURRENT_SESSIONS: u32 = super::lifecycle::DEFAULT_MAX_CONCURRENT_SESSIONS;

pub const MEMORY_SCOPE: &str = "agent";

pub const EVERY_TOOL: &str = "every tool this build has";

pub fn install_dir(layout: &crate::storage::Layout, name: &str) -> Option<std::path::PathBuf> {
    crate::storage::child_named(&layout.agents(), name)
}

pub fn effective_access(layout: &crate::storage::Layout, agent: &Agent) -> Result<Access, String> {
    Ok(super::index::row_of(layout, &agent.name)?
        .overlay
        .apply(&agent.access))
}

pub fn own_folder(layout: &crate::storage::Layout, name: &str) -> std::path::PathBuf {
    layout.root().join("agent-folders").join(name)
}

fn check_own_agent_folder_location(layout: &crate::storage::Layout, agent: &Agent) -> Result<(), String> {
    let own = own_folder(layout, &agent.name);
    for path in [own.parent().unwrap(), own.as_path()] {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(format!("{} is not an ordinary agent folder. Remove the link or file before this agent starts.", path.display()));
            }
            Err(why) if why.kind() != std::io::ErrorKind::NotFound => return Err(format!("{} could not be checked: {why}", path.display())),
            _ => {}
        }
    }
    Ok(())
}

pub fn folder_it_works_in(layout: &crate::storage::Layout, agent: &Agent, asked: &std::path::Path) -> Result<std::path::PathBuf, String> {
    super::uninstall::require_no_uninstall(layout, &agent.name)?;
    let confined = project_confinement(layout, agent)?;
    let own = own_folder(layout, &agent.name);
    if !confined.projects.iter().any(|project| super::access::same_project(project, &own.display().to_string())) {
        return Ok(asked.to_path_buf());
    }
    if confined.projects.iter().any(|project| super::access::same_project(project, &asked.display().to_string())) {
        return Ok(asked.to_path_buf());
    }
    std::fs::create_dir_all(&own).map_err(|why| format!("`{}` works in its own folder, and {} could not be made: {why}", agent.name, own.display()))?;
    Ok(own)
}

pub fn project_confinement(
    layout: &crate::storage::Layout,
    agent: &Agent,
) -> Result<Access, String> {
    let overlay = super::index::row_of(layout, &agent.name)?.overlay;
    project_confinement_for_overlay(layout, agent, &overlay)
}

pub(crate) fn project_confinement_for_overlay(
    layout: &crate::storage::Layout,
    agent: &Agent,
    overlay: &super::access::Overlay,
) -> Result<Access, String> {
    let mut access = overlay.apply(&agent.access);
    if agent.access.own_folder_only || access.projects.is_empty() {
        check_own_agent_folder_location(layout, agent)?;
        access.projects.push(own_folder(layout, &agent.name).display().to_string());
    }
    let folders = crate::sandbox::spawn::resolved_home_path(&layout.root().join("agent-folders"));
    let own = crate::sandbox::spawn::resolved_home_path(&own_folder(layout, &agent.name));
    for project in &access.projects {
        let path = crate::config::load::expand_home(project);
        let path = crate::sandbox::spawn::resolved_home_path(&path);
        if path.starts_with(&folders) { check_own_agent_folder_location(layout, agent)?; }
        if path.starts_with(&folders) && !path.starts_with(&own) {
            return Err(format!("`{}` cannot work in another agent's folder. Choose its own folder at {} or an ordinary project directory.", agent.name, own.display()));
        }
    }
    Ok(access)
}

pub fn message_confinement(
    layout: &crate::storage::Layout,
    agent: &Agent,
) -> Result<bool, String> {
    let overlay = super::index::row_of(layout, &agent.name)?.overlay;
    Ok(!agent.access.can_message.is_empty()
        || !overlay.granted_can_message.is_empty()
        || !overlay.revoked_can_message.is_empty())
}

pub fn can_message(layout: &crate::storage::Layout, agent: &str) -> Result<Vec<String>, String> {
    if agent == super::team::OPERATOR {
        return Ok(Vec::new());
    }
    let Some(parsed) = super::builtin::agent(layout, agent) else {
        return Ok(Vec::new());
    };
    Ok(effective_access(layout, &parsed)?.can_message)
}

pub enum Package {
    At(std::path::PathBuf),
    Absent,
    Unexaminable { why: String, kind: std::io::ErrorKind },
}

const MOST_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;

pub fn package_of(layout: &crate::storage::Layout, name: &str) -> Package {
    let Some(dir) = crate::storage::child_named(&layout.agents(), name) else {
        return Package::Absent;
    };
    let manifest = dir.join(MANIFEST_FILE);
    match crate::security::outbound::read_text_within(&manifest, MOST_MANIFEST_BYTES) {
        Ok(_) => Package::At(dir),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Package::Absent,
        Err(err) => Package::Unexaminable {
            why: format!("{}: {} Reinstall the agent to replace its manifest.", manifest.display(), crate::security::outbound::said_whole(&err)),
            kind: err.kind(),
        },
    }
}

pub fn load_installed(dir: &str, text: &str) -> Result<Agent, ManifestError> {
    let agent = load(dir, text)?;
    match agent.name == dir {
        true => Ok(agent),
        false => Err(ManifestError::NameIsNotItsDirectory {
            dir: dir.to_string(),
            name: agent.name,
        }),
    }
}

pub fn installed(layout: &crate::storage::Layout) -> Vec<Agent> {
    listing(layout).agents
}

fn repair_for_a_manifest_that_does_not_load(err: &ManifestError) -> String {
    let said = crate::security::outbound::said_whole(err);
    match err {
        ManifestError::NameIsNotItsDirectory { .. } | ManifestError::ContradictoryTools { .. } => said,
        _ => format!("{said} Reinstall the agent if its manifest was edited since it was installed; if the package itself fails this check, its author must repair it."),
    }
}

pub struct Unread {
    pub name: String,
    pub why: String,
    pub never_read: bool,
}

pub struct Listing {
    pub agents: Vec<Agent>,
    pub unread: Vec<Unread>,
    pub whole: bool,
}

pub fn listing(layout: &crate::storage::Layout) -> Listing {
    let mut out = Listing {
        agents: Vec::new(),
        unread: Vec::new(),
        whole: true,
    };
    let listing = match std::fs::read_dir(layout.agents()) {
        Ok(listing) => listing,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return out,
        Err(_) => {
            out.whole = false;
            return out;
        }
    };
    for item in listing {
        let Ok(item) = item else {
            out.whole = false;
            continue;
        };
        let dir = item.path();
        let name = dir.file_name().unwrap_or_default().to_string_lossy().to_string();
        match std::fs::metadata(&dir) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => continue,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                out.unread.push(Unread {
                    name,
                    why: format!("what {} is cannot be told: {err}", dir.display()),
                    never_read: true,
                });
                continue;
            }
        }
        if let Ok(header) = crate::contribution::Header::find(&dir, crate::contribution::Kind::Agent)
            && let Err(why) = header.loadable()
        {
            out.unread.push(Unread {
                name,
                why,
                never_read: false,
            });
            continue;
        }
        match crate::security::outbound::read_text_within(&dir.join(MANIFEST_FILE), MOST_MANIFEST_BYTES) {
            Ok(body) => match load_installed(&name, &body) {
                Ok(agent) => out.agents.push(agent),
                Err(err) => out.unread.push(Unread {
                    name,
                    why: repair_for_a_manifest_that_does_not_load(&err),
                    never_read: false,
                }),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => out.unread.push(Unread {
                name,
                why: format!("its manifest cannot be read: {} Reinstall the agent to replace its manifest.", crate::security::outbound::said_whole(&err)),
                never_read: true,
            }),
        }
    }
    out.agents.sort_by(|a, b| a.name.cmp(&b.name));
    out.unread.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn unread(layout: &crate::storage::Layout) -> Vec<Unread> {
    listing(layout).unread
}

pub fn unread_named(layout: &crate::storage::Layout, agent: &str) -> Option<String> {
    unread(layout)
        .into_iter()
        .find(|held| held.name == agent)
        .map(|held| held.why)
}

pub fn faults(layout: &crate::storage::Layout) -> Vec<String> {
    let mut out = Vec::new();
    let home = layout.agents();
    let listing = match std::fs::read_dir(&home) {
        Ok(listing) => listing,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return out,
        Err(err) => {
            out.push(format!(
                "the agents at {} cannot be listed, so nothing here says which are \
                 installed: {err}",
                home.display()
            ));
            return out;
        }
    };
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    for item in listing {
        let item = match item {
            Ok(item) => item,
            Err(err) => {
                out.push(format!(
                    "an entry under {} cannot be read, so an agent may be installed \
                     that nothing here lists: {err}",
                    home.display()
                ));
                continue;
            }
        };
        match std::fs::metadata(item.path()) {
            Ok(held) if held.is_dir() => dirs.push(item.path()),
            Ok(_) => {}
            Err(err) => out.push(format!(
                "what {} is cannot be told, so an agent may be installed that nothing \
                 here lists: {err}",
                item.path().display()
            )),
        }
    }
    dirs.sort();
    for dir in dirs {
        let name = dir.file_name().unwrap_or_default().to_string_lossy();
        let body = match crate::security::outbound::read_text_within(&dir.join(MANIFEST_FILE), MOST_MANIFEST_BYTES) {
            Ok(body) => body,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                out.push(format!(
                    "the manifest of `{name}` cannot be read, so what it may do is not \
                     known: {} Reinstall the agent to replace its manifest.",
                    crate::security::outbound::said_whole(&err)
                ));
                continue;
            }
        };
        if let Err(err) = load_installed(&name, &body) {
            out.push(repair_for_a_manifest_that_does_not_load(&err));
        }
    }
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Budget {
    pub monthly_cost_limit: Option<f64>,
    pub daily_cost_limit: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BudgetEnforcement {
    NoLimit,
    Enforced,
    Unenforceable { warning: String },
}

impl Budget {
    pub fn declared(&self) -> bool {
        self.monthly_cost_limit.is_some() || self.daily_cost_limit.is_some()
    }

    pub fn enforcement(&self, adapter: &str, provider: &str) -> BudgetEnforcement {
        if !self.declared() {
            return BudgetEnforcement::NoLimit;
        }
        if crate::gateway::usage::self_hosted(adapter, provider) {
            return BudgetEnforcement::NoLimit;
        }
        if crate::gateway::usage::capabilities(provider).supports_per_request_cost {
            BudgetEnforcement::Enforced
        } else {
            let warning = match crate::cli::providers::find(provider) {
                Some(known) if known.key != "custom" => format!(
                    "This agent declares a cost limit, but the `{provider}` provider reports no \
                     per-request cost. The limit cannot be enforced: a cost comes from the \
                     provider's own API, and the daemon does not estimate one."
                ),
                _ => format!(
                    "This agent declares a cost limit on {}, and whether it reports a cost with \
                     each answer is not something this build knows. The limit holds only on \
                     answers that carry one; the spend above is what was counted, and the \
                     daemon does not estimate the rest.",
                    match provider.is_empty() {
                        true => "a model this machine cannot name".to_string(),
                        false => format!("the `{provider}` endpoint"),
                    }
                ),
            };
            BudgetEnforcement::Unenforceable { warning }
        }
    }

    pub fn exceeded(
        &self,
        spent_today: Option<f64>,
        spent_month: Option<f64>,
    ) -> Option<&'static str> {
        if let (Some(spent), Some(limit)) = (spent_today, self.daily_cost_limit)
            && spent >= limit
        {
            return Some("daily_cost_limit");
        }
        if let (Some(spent), Some(limit)) = (spent_month, self.monthly_cost_limit)
            && spent >= limit
        {
            return Some("monthly_cost_limit");
        }
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Runtime {
    pub model: Option<String>,
    pub child_models: Vec<String>,
    pub mode: Option<String>,
    pub skills: Vec<String>,
    pub allowed_tools: Option<Vec<String>>,
    pub disallowed_tools: Vec<String>,
    pub max_turns: Option<u32>,
    pub timeout_sec: Option<u64>,
    pub max_concurrent_sessions: u32,
    pub always_on: bool,
}

impl Runtime {
    pub fn permits_tool(&self, tool: &str) -> bool {
        let matches = |list: &[String]| {
            list.iter()
                .any(|declared| declared.eq_ignore_ascii_case(tool))
        };
        if matches(&self.disallowed_tools) {
            return false;
        }
        self.allowed_tools.as_deref().is_none_or(matches)
    }

    pub fn refusal(&self, agent: &str, tool: &str) -> String {
        if self
            .disallowed_tools
            .iter()
            .any(|d| d.eq_ignore_ascii_case(tool))
        {
            return format!(
                "Agent `{agent}` declares `{tool}` in disallowed_tools, so this session cannot call it. Only the operator may review and approve a change to this agent's tool permissions. The manual explains this under \"Tool limits\"."
            );
        }
        format!(
            "Agent `{agent}` declares allowed_tools ({}), which does not include `{tool}`. An explicit empty list permits no tools. Only the operator may review and approve a change to this agent's tool permissions. The manual explains this under \"Tool limits\".",
            self.allowed_tools.as_deref().unwrap_or_default().join(", ")
        )
    }
}

impl Default for Runtime {
    fn default() -> Runtime {
        Runtime {
            model: None,
            child_models: Vec::new(),
            mode: None,
            skills: Vec::new(),
            allowed_tools: None,
            disallowed_tools: Vec::new(),
            max_turns: None,
            timeout_sec: None,
            max_concurrent_sessions: DEFAULT_MAX_CONCURRENT_SESSIONS,
            always_on: false,
        }
    }
}

impl Runtime {
    pub fn modeless(&self) -> bool {
        self.declared_mode().is_none()
    }

    pub fn declared_mode(&self) -> Option<&str> {
        self.mode.as_deref().filter(|name| !name.trim().is_empty())
    }

    pub fn declared_model(&self) -> Option<&str> {
        self.model.as_deref().filter(|id| !id.trim().is_empty())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TeamRef {
    pub name: Option<String>,
    pub reports_to: Option<String>,
    pub peers: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Platforms {
    pub identities: Vec<(String, String)>,
}

impl Platforms {
    pub fn identity(&self, platform: &str) -> Option<&str> {
        self.identities
            .iter()
            .find(|(p, _)| p == platform)
            .map(|(_, id)| id.as_str())
    }

    pub fn is_empty(&self) -> bool {
        self.identities.is_empty()
    }
}

pub const OSI_APPROVED: &[&str] = &[
    "0BSD", "AAL", "AFL-3.0", "AGPL-3.0", "APL-1.0", "APSL-2.0", "Apache-1.1", "Apache-2.0",
    "Artistic-2.0", "BSD-1-Clause", "BSD-2-Clause", "BSD-2-Clause-Patent", "BSD-3-Clause",
    "BSD-3-Clause-LBNL", "BSL-1.0", "BlueOak-1.0.0", "CAL-1.0", "CATOSL-1.1", "CDDL-1.0",
    "CECILL-2.1", "CERN-OHL-P-2.0", "CERN-OHL-S-2.0", "CERN-OHL-W-2.0", "CNRI-Python",
    "CPAL-1.0", "CUA-OPL-1.0", "ECL-1.0", "ECL-2.0", "EFL-2.0", "EPL-1.0", "EPL-2.0",
    "EUDatagrid", "EUPL-1.1", "EUPL-1.2", "Entessa", "Fair", "Frameworx-1.0", "GPL-2.0",
    "GPL-3.0", "HPND", "ICU", "IPA", "IPL-1.0", "ISC", "Intel", "LGPL-2.1", "LGPL-3.0",
    "LPL-1.0", "LPL-1.02", "LPPL-1.3c", "LiLiQ-P-1.1", "LiLiQ-R-1.1", "LiLiQ-Rplus-1.1", "MIT",
    "MIT-0", "MIT-Modern-Variant", "MPL-1.0", "MPL-1.1", "MPL-2.0",
    "MPL-2.0-no-copyleft-exception", "MS-PL", "MS-RL", "MirOS", "Motosoto", "MulanPSL-2.0",
    "Multics", "NASA-1.3", "NCSA", "NGPL", "NPOSL-3.0", "NTP", "Naumen", "OCLC-2.0", "OFL-1.1",
    "OGTSL", "OLDAP-2.8", "OSET-PL-2.1", "OSL-1.0", "OSL-2.0", "OSL-2.1", "OSL-3.0", "PHP-3.0",
    "PHP-3.01", "PostgreSQL", "Python-2.0", "QPL-1.0", "RPL-1.1", "RPL-1.5", "RPSL-1.0",
    "RSCPL", "SPL-1.0", "SimPL-2.0", "Sleepycat", "UCL-1.0", "UPL-1.0", "Unicode-DFS-2016",
    "Unlicense", "VSL-1.0", "W3C", "Watcom-1.0", "Xnet", "ZPL-2.0", "ZPL-2.1", "Zlib",
];

fn reads_as_an_expression(expression: &str) -> bool {
    let spaced = expression.replace('(', " ( ").replace(')', " ) ");
    let tokens: Vec<&str> = spaced.split_whitespace().collect();
    let mut depth = 0usize;
    let mut wants_a_term = true;
    let mut wants_an_exception = false;
    for token in &tokens {
        if wants_an_exception {
            if matches!(*token, "(" | ")" | "AND" | "OR" | "WITH") {
                return false;
            }
            wants_an_exception = false;
            continue;
        }
        match (*token, wants_a_term) {
            ("WITH", false) => wants_an_exception = true,
            ("WITH", true) => return false,
            ("(", true) => depth += 1,
            (")", false) if depth > 0 => depth -= 1,
            ("AND" | "OR", false) => wants_a_term = true,
            ("(" | ")" | "AND" | "OR", _) => return false,
            (_, true) => wants_a_term = false,
            (_, false) => return false,
        }
    }
    !tokens.is_empty() && !wants_a_term && !wants_an_exception && depth == 0
}

pub fn not_osi_approved(expression: &str) -> Option<String> {
    if !expression.trim().is_empty() && !reads_as_an_expression(expression) {
        return Some(expression.to_string());
    }
    let words: Vec<&str> = expression
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
        .filter(|word| !word.is_empty())
        .collect();
    let ids: Vec<&str> = words
        .iter()
        .enumerate()
        .filter(|(at, word)| !matches!(**word, "OR" | "AND" | "WITH") && (*at == 0 || words[at - 1] != "WITH"))
        .map(|(_, word)| *word)
        .collect();
    if ids.is_empty() {
        return Some(expression.to_string());
    }
    ids.into_iter()
        .find(|id| {
            let base = id
                .strip_suffix("-or-later")
                .or_else(|| id.strip_suffix("-only"))
                .or_else(|| id.strip_suffix('+'))
                .unwrap_or(id);
            !OSI_APPROVED.iter().any(|known| known.eq_ignore_ascii_case(base))
        })
        .map(str::to_string)
}

pub fn check_platform_identity(platform: &str, identity: &str) -> Result<(), &'static str> {
    match platform {
        "telegram" => {
            let Some(handle) = identity.strip_prefix('@') else {
                return Err("a Telegram username must start with `@`");
            };
            if handle.is_empty() {
                return Err("a Telegram username needs at least one character after the `@`");
            }
            if !handle
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Err("a Telegram username may only contain letters, digits and underscores");
            }
            Ok(())
        }
        "discord" => {
            if identity.is_empty() {
                return Err("a Discord application ID cannot be empty");
            }
            Ok(())
        }
        "slack" => {
            if identity.is_empty() {
                return Err("a Slack bot user ID cannot be empty");
            }
            if !identity.starts_with('U') && !identity.starts_with('W') {
                return Err(
                    "a Slack bot user ID starts with `U` (or `W`), and is the `user_id` from auth.test rather than the `bot_id`",
                );
            }
            if !identity
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            {
                return Err("a Slack bot user ID is upper-case letters and digits only");
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HookOverrides {
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub name: String,
    pub version: String,
    pub summary: String,
    pub license: String,
    pub created_by: Option<String>,
    pub modified_by: Option<String>,
    pub role: String,
    pub persona: String,
    pub runtime: Runtime,
    pub budget: Budget,
    pub schedule: Schedule,
    pub scheduled_task: Option<String>,
    pub platforms: Platforms,
    pub team: TeamRef,
    pub access: Access,
    pub bundle: Bundle,
    pub hooks: HookOverrides,
    pub triggers: Triggers,
    pub reference_models: Vec<String>,
}

impl Agent {
    pub fn reach(&self) -> crate::contribution::approval::Reach {
        let memory: Vec<String> = self
            .access
            .can_read_memory
            .iter()
            .map(|grant| grant.to_entry())
            .collect();
        crate::contribution::approval::Reach::new()
            .confine("projects", &self.access.projects)
            .allow("can_message", &self.access.can_message)
            .allow("can_read_memory", &memory)
            .allow("allowed_tools", &self.runtime.allowed_tools.clone().unwrap_or_else(|| vec![EVERY_TOOL.to_string()]))
            .deny("disallowed_tools", &self.runtime.disallowed_tools)
            .allow("hooks_enabled", &self.hooks.enabled)
            .flag("home_devices", self.access.home_devices)
            .flag("works_outside_its_own_folder", !self.access.own_folder_only)
            .allow("trigger_paths", &self.triggers.paths)
            .scope("trigger_tools", &match self.triggers.tools.is_empty() { true => "every tool".to_string(), false => { let mut tools = self.triggers.tools.clone(); tools.sort(); tools.join(", ") } })
            .flag("always_on", self.runtime.always_on)
            .scope("mode", self.runtime.mode.as_deref().unwrap_or("none"))
            .scope("model", self.runtime.model.as_deref().unwrap_or("the operator's"))
            .scope("child_models", &serde_json::to_string(&self.runtime.child_models).unwrap())
            .allow("skills", &self.runtime.skills)
            .scope("max_turns", &self.runtime.max_turns.map_or("no limit".to_string(), |turns| turns.to_string()))
            .scope("timeout_sec", &self.runtime.timeout_sec.map_or("no limit".to_string(), |secs| secs.to_string()))
            .scope("max_concurrent_sessions", &self.runtime.max_concurrent_sessions.to_string())
            .scope("daily_cost_limit", &self.budget.daily_cost_limit.map_or("no limit".to_string(), |limit| limit.to_string()))
            .scope("monthly_cost_limit", &self.budget.monthly_cost_limit.map_or("no limit".to_string(), |limit| limit.to_string()))
            .scope("schedule", self.schedule.cron_expression().unwrap_or("event-driven"))
            .allow("platforms", &self.platforms.identities.iter().map(|(platform, identity)| format!("{platform}:{identity}")).collect::<Vec<_>>())
    }

    pub fn compartment(&self) -> super::access::Compartment {
        super::access::Compartment::new(&self.name, self.access.clone())
    }

    pub fn preload_persona(&self) -> &str {
        &self.persona
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    Syntax {
        dir: String,
        detail: String,
    },
    MissingField {
        dir: String,
        field: String,
    },
    BadValue {
        dir: String,
        field: String,
        found: String,
        allowed: &'static str,
    },
    BadName {
        dir: String,
        name: String,
        why: &'static str,
    },
    ContradictoryTools {
        dir: String,
        tools: Vec<String>,
    },
    UnfireableSchedule {
        dir: String,
        detail: String,
    },
    DisablesSafetyHook {
        dir: String,
        hook: String,
    },
    HasPermissionsSection {
        dir: String,
    },
    RelativeProject {
        dir: String,
        detail: String,
    },
    NameIsNotItsDirectory {
        dir: String,
        name: String,
    },
}

const REQUIRED_IN_AN_AGENT: &[&str] = &[
    "agent.name",
    "agent.version",
    "agent.summary",
    "agent.license",
    "identity.role",
    "identity.persona",
    "memory.scope",
    "schedule.type",
];

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let said = match self {
            ManifestError::Syntax { dir, detail } => format!(
                "Agent `{dir}` manifest is not valid TOML: {detail}. Agent not loaded."
            ),
            ManifestError::MissingField { dir, field } => format!(
                "Agent `{dir}` manifest missing required field `{field}`. An agent manifest \
                 needs {}. Agent not loaded.",
                REQUIRED_IN_AN_AGENT.join(", ")
            ),
            ManifestError::BadValue {
                dir,
                field,
                found,
                allowed,
            } => format!(
                "Agent `{dir}` manifest field `{field}` has unknown value `{found}`. Allowed: \
                 {allowed}. Agent not loaded."
            ),
            ManifestError::BadName { dir, name, why } => format!(
                "Agent `{dir}` has invalid name `{name}`: {why}. Agent not loaded."
            ),
            ManifestError::ContradictoryTools { dir, tools } => format!(
                "Agent `{dir}` lists {} in both allowed_tools and disallowed_tools. Remove the \
                 contradiction; the manifest must say what it means.",
                tools.join(", ")
            ),
            ManifestError::UnfireableSchedule { dir, detail } => format!(
                "Agent `{dir}` schedule can never fire: {detail}. The agent would silently never \
                 run."
            ),
            ManifestError::DisablesSafetyHook { dir, hook } => format!(
                "Agent `{dir}` tries to disable the daemon safety hook `{hook}`. The [hooks] \
                 section is a tightening layer only; daemon-level safety hooks cannot be disabled."
            ),
            ManifestError::HasPermissionsSection { dir } => format!(
                "Agent `{dir}` declares a [permissions] section. Agents have no permission \
                 manifest of their own: allowed_tools narrows the tool set and every call runs the \
                 full permission pipeline."
            ),
            ManifestError::RelativeProject { dir, detail } => format!(
                "Agent `{dir}`: {detail} Agent not loaded, because a relative entry would never \
                 match and the agent would be denied a project it was assigned."
            ),
            ManifestError::NameIsNotItsDirectory { dir, name } => format!(
                "Agent `{dir}` is named `{name}` in its manifest. Agent not loaded, because \
                 an agent is reached by its name - its memory, its index row and its \
                 package are all filed under it - and a package standing anywhere else \
                 is reached by neither name. Rename the directory to `{name}`, or the \
                 manifest to `{dir}`."
            ),
        };
        f.write_str(&crate::cli::ui::sanitize::for_display(&said))
    }
}

pub fn check_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("it is empty");
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err("it is longer than 64 characters");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err("only lowercase letters, digits and hyphens are allowed");
    }
    Ok(())
}

pub fn is_its_own_key(name: &str) -> bool {
    super::Partitions::key_of(name) == name
}

pub fn check_agent_name(name: &str) -> Result<(), &'static str> {
    check_name(name)?;
    if crate::memory::sanitize_project_path(name) != name {
        return Err("it starts or ends with a hyphen, and two agents whose names \
                    differ only there would share one memory partition");
    }
    if name == super::team::OPERATOR {
        return Err("it is the name the person running Resolute answers to, and \
                    an agent holding it would reach their memory and delegate as \
                    them");
    }
    Ok(())
}

pub fn check_semver(version: &str) -> Result<(), &'static str> {
    let core = version
        .split_once('+')
        .map_or(version, |(core, _)| core)
        .split_once('-')
        .map_or_else(
            || version.split_once('+').map_or(version, |(core, _)| core),
            |(core, _)| core,
        );
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 {
        return Err("semver needs three dot-separated parts");
    }
    if !parts
        .iter()
        .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    {
        return Err("major, minor and patch must all be numbers");
    }
    Ok(())
}

fn held<'a>(doc: &'a Document<&str>, table: &str, key: &str) -> Option<&'a Item> {
    doc.get(table)?.get(key)
}

fn shown(item: &impl std::fmt::Display) -> String {
    item.to_string().trim().to_string()
}

fn str_at(doc: &Document<&str>, table: &str, key: &str) -> Result<Option<String>, String> {
    match held(doc, table, key) {
        None => Ok(None),
        Some(item) => item.as_str().map(|text| Some(text.to_string())).ok_or_else(|| shown(item)),
    }
}

fn strings(doc: &Document<&str>, table: &str, key: &str) -> Result<Vec<String>, String> {
    let Some(item) = held(doc, table, key) else {
        return Ok(Vec::new());
    };
    let Some(array) = item.as_array() else {
        return Err(shown(item));
    };
    array
        .iter()
        .map(|value| value.as_str().map(str::to_string).ok_or_else(|| shown(value)))
        .collect()
}

fn flag_at(doc: &Document<&str>, table: &str, key: &str) -> Result<bool, String> {
    match held(doc, table, key) {
        None => Ok(false),
        Some(item) => item.as_bool().ok_or_else(|| shown(item)),
    }
}

fn int_at(doc: &Document<&str>, table: &str, key: &str) -> Result<Option<i64>, String> {
    match held(doc, table, key) {
        None => Ok(None),
        Some(item) => item.as_integer().map(Some).ok_or_else(|| shown(item)),
    }
}

fn float_at(doc: &Document<&str>, table: &str, key: &str) -> Result<Option<f64>, String> {
    match held(doc, table, key) {
        None => Ok(None),
        Some(item) => item
            .as_float()
            .or_else(|| item.as_integer().map(|i| i as f64))
            .map(Some)
            .ok_or_else(|| shown(item)),
    }
}

fn spend_limit(
    doc: &Document<&str>,
    key: &str,
    bad_value: &dyn Fn(&str, String, &'static str) -> ManifestError,
) -> Result<Option<f64>, ManifestError> {
    let field = format!("budget.{key}");
    match float_at(doc, "budget", key).map_err(|found| bad_value(&field, found, "a finite number of dollars"))? {
        Some(limit) if !limit.is_finite() => Err(bad_value(
            &field,
            limit.to_string(),
            "a finite number of dollars",
        )),
        held => Ok(held),
    }
}

pub fn load(dir: &str, text: &str) -> Result<Agent, ManifestError> {
    let doc = Document::parse(text).map_err(|err| ManifestError::Syntax {
        dir: dir.to_string(),
        detail: err.to_string().lines().next().unwrap_or("").to_string(),
    })?;

    if doc.get("permissions").is_some() {
        return Err(ManifestError::HasPermissionsSection {
            dir: dir.to_string(),
        });
    }

    let bad_value = |field: &str, found: String, allowed: &'static str| ManifestError::BadValue {
        dir: dir.to_string(),
        field: field.to_string(),
        found,
        allowed,
    };
    let text_at = |table: &str, key: &str| -> Result<Option<String>, ManifestError> {
        str_at(&doc, table, key).map_err(|found| bad_value(&format!("{table}.{key}"), found, "text in quotes"))
    };
    let list = |table: &str, key: &str| -> Result<Vec<String>, ManifestError> {
        strings(&doc, table, key).map_err(|found| {
            bad_value(&format!("{table}.{key}"), found, "a list of text values, such as [\"Read\", \"Grep\"]")
        })
    };
    let whole = |table: &str, key: &str| -> Result<Option<i64>, ManifestError> {
        int_at(&doc, table, key).map_err(|found| bad_value(&format!("{table}.{key}"), found, "a whole number"))
    };
    let flag = |table: &str, key: &str| -> Result<bool, ManifestError> {
        flag_at(&doc, table, key).map_err(|found| bad_value(&format!("{table}.{key}"), found, "true or false"))
    };
    let required = |table: &str, key: &str| -> Result<String, ManifestError> {
        text_at(table, key)?.ok_or_else(|| ManifestError::MissingField {
            dir: dir.to_string(),
            field: format!("{table}.{key}"),
        })
    };

    let name = required("agent", "name")?;
    check_agent_name(&name).map_err(|why| ManifestError::BadName {
        dir: dir.to_string(),
        name: name.clone(),
        why,
    })?;
    let version = required("agent", "version")?;
    check_semver(&version).map_err(|why| ManifestError::BadValue {
        dir: dir.to_string(),
        field: "agent.version".into(),
        found: version.clone(),
        allowed: match why {
            "semver needs three dot-separated parts" => "MAJOR.MINOR.PATCH",
            _ => "numeric MAJOR.MINOR.PATCH",
        },
    })?;
    let summary = required("agent", "summary")?;
    let license = required("agent", "license")?;
    if let Some(unknown) = not_osi_approved(&license) {
        return Err(ManifestError::BadValue {
            dir: dir.to_string(),
            field: "agent.license".into(),
            found: unknown,
            allowed: "an OSI-approved license by its SPDX identifier, such as AGPL-3.0, MIT or \
                      Apache-2.0, or such identifiers joined by AND or OR, with parentheses \
                      that close; a Freedom LLM agent is AGPL-3.0",
        });
    }

    let role = required("identity", "role")?;
    let persona = required("identity", "persona")?;

    let scope = required("memory", "scope")?;
    if scope != MEMORY_SCOPE {
        return Err(bad_value("memory.scope", scope, "agent"));
    }

    let schedule_type = required("schedule", "type")?;
    let cron = text_at("schedule", "cron")?;
    let scheduled_task = text_at("schedule", "task")?;
    let schedule = Schedule::parse(&schedule_type, cron.as_deref()).map_err(|err| match err {
        ScheduleError::UnknownType(found) => {
            bad_value("schedule.type", found, "event-driven, cron, both")
        }
        ScheduleError::MissingCron => ManifestError::UnfireableSchedule {
            dir: dir.to_string(),
            detail: format!("type is `{schedule_type}` but no `cron` expression is declared"),
        },
        ScheduleError::InvalidCron(found) => ManifestError::UnfireableSchedule {
            dir: dir.to_string(),
            detail: format!("`{found}` is not a valid five-field cron expression"),
        },
    })?;

    let max_concurrent_sessions = match whole("runtime", "max_concurrent_sessions")? {
        None => DEFAULT_MAX_CONCURRENT_SESSIONS,
        Some(n) if n >= 1 => n as u32,
        Some(n) => {
            return Err(bad_value(
                "runtime.max_concurrent_sessions",
                n.to_string(),
                "an integer >= 1",
            ));
        }
    };

    let at_least_one = |key: &'static str| match whole("runtime", key)? {
        None => Ok(None),
        Some(n) if n >= 1 && n <= i64::from(u32::MAX) => Ok(Some(n)),
        Some(n) => Err(bad_value(
            &format!("runtime.{key}"),
            n.to_string(),
            "an integer from 1 to 4294967295",
        )),
    };
    let max_turns = at_least_one("max_turns")?.map(|n| n as u32);
    let timeout_sec = at_least_one("timeout_sec")?.map(|n| n as u64);

    let runtime = Runtime {
        model: text_at("runtime", "model")?,
        child_models: list("runtime", "child_models")?,
        mode: text_at("runtime", "mode")?,
        skills: list("runtime", "skills")?,
        allowed_tools: doc.get("runtime").and_then(|table| table.get("allowed_tools"))
            .map(|_| list("runtime", "allowed_tools")).transpose()?,
        disallowed_tools: list("runtime", "disallowed_tools")?,
        max_turns,
        timeout_sec,
        max_concurrent_sessions,
        always_on: flag("runtime", "always_on")?,
    };

    let contradictions: Vec<String> = runtime
        .allowed_tools
        .as_deref().unwrap_or_default().iter()
        .filter(|t| runtime.disallowed_tools.contains(t))
        .cloned()
        .collect();
    if !contradictions.is_empty() {
        return Err(ManifestError::ContradictoryTools {
            dir: dir.to_string(),
            tools: contradictions,
        });
    }

    let mut platforms = Platforms::default();
    if let Some(table) = doc.get("platforms").and_then(Item::as_table) {
        for (platform, value) in table.iter() {
            let Some(identity) = value.as_str() else {
                return Err(bad_value(
                    &format!("platforms.{platform}"),
                    shown(value),
                    "the bot's identity in quotes, such as \"@scout_bot\" or \"1234567890\"",
                ));
            };
            check_platform_identity(platform, identity).map_err(|why| ManifestError::BadValue {
                dir: dir.to_string(),
                field: format!("platforms.{platform}"),
                found: identity.to_string(),
                allowed: why,
            })?;
            platforms
                .identities
                .push((platform.to_string(), identity.to_string()));
        }
    }

    let mut access = Access {
        projects: list("access", "projects")?,
        can_message: list("access", "can_message")?,
        can_read_memory: Vec::new(),
        own_folder_only: flag("access", "own_folder_only")?,
        home_devices: flag("access", "home_devices")?,
        shared_memory: false,
    };
    for project in &access.projects {
        crate::agents::access::check_project_entry(project).map_err(|detail| {
            ManifestError::RelativeProject {
                dir: dir.to_string(),
                detail,
            }
        })?;
    }
    for raw in list("access", "can_read_memory")? {
        let grant = MemoryGrant::parse(&raw).ok_or_else(|| {
            bad_value(
                "access.can_read_memory",
                raw.clone(),
                "project:<full path> or agent:<name>",
            )
        })?;
        if let MemoryGrant::Project(path) = &grant {
            crate::agents::access::check_project_entry(path).map_err(|detail| {
                ManifestError::RelativeProject {
                    dir: dir.to_string(),
                    detail: detail.replace("`[access] projects`", "`can_read_memory`"),
                }
            })?;
        }
        access.can_read_memory.push(grant);
    }

    for dependency in list("bundle", "dependencies")? {
        if crate::agents::bundle::Dependency::parse(&dependency).is_none() {
            return Err(bad_value(
                "bundle.dependencies",
                dependency,
                "skill:, mode:, mcp: or plugin: followed by <name>@<semver-range>",
            ));
        }
    }

    let reference_models = list("evals", "reference_models")?;
    if let Some(pathfinder) = reference_models
        .iter()
        .find(|model| model.to_ascii_lowercase().contains("pathfinder"))
    {
        return Err(bad_value(
            "evals.reference_models",
            pathfinder.clone(),
            "reference classes such as qwen-class, gemma-class or glm-class; a Pathfinder model is not a reference",
        ));
    }

    let hooks = HookOverrides {
        enabled: list("hooks", "enabled")?,
        disabled: list("hooks", "disabled")?,
    };
    for hook in &hooks.disabled {
        let safety = crate::hooks::DAEMON_SAFETY_NAMES.contains(&hook.as_str())
            || crate::hooks::hook(hook).is_some_and(|builtin| builtin.daemon_safety);
        if safety {
            return Err(ManifestError::DisablesSafetyHook {
                dir: dir.to_string(),
                hook: hook.clone(),
            });
        }
    }

    let trigger_paths: Vec<String> = doc
        .get("triggers")
        .and_then(|t| t.get("match"))
        .and_then(Item::as_array_of_tables)
        .map(|tables| {
            tables
                .iter()
                .filter_map(|t| t.get("path").and_then(|p| p.as_str()))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    for glob in &trigger_paths {
        if crate::skills::manifest::trigger_path_fault(glob).is_some() {
            return Err(bad_value(
                "triggers.match.path",
                glob.clone(),
                "a path inside the project: no absolute path, no `..`, no `~`",
            ));
        }
    }
    let triggers = Triggers {
        paths: trigger_paths,
        tools: list("triggers", "tools")?,
    };

    Ok(Agent {
        name,
        version,
        summary,
        license,
        created_by: text_at("agent", "created_by")?,
        modified_by: text_at("agent", "modified_by")?,
        role,
        persona,
        runtime,
        budget: Budget {
            monthly_cost_limit: spend_limit(&doc, "monthly_cost_limit", &bad_value)?,
            daily_cost_limit: spend_limit(&doc, "daily_cost_limit", &bad_value)?,
        },
        schedule,
        scheduled_task,
        platforms,
        team: TeamRef {
            name: text_at("team", "name")?,
            reports_to: text_at("team", "reports_to")?,
            peers: list("team", "peers")?,
        },
        access,
        bundle: Bundle {
            dependencies: list("bundle", "dependencies")?,
            auto_install: false,
        },
        hooks,
        triggers,
        reference_models,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rig(tag: &str) -> (std::path::PathBuf, crate::storage::Layout) {
        let dir = crate::storage::scratch::root().join(format!(
            "agent-faults-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = crate::storage::Layout::at(&dir);
        std::fs::create_dir_all(layout.agents()).unwrap();
        (dir, layout)
    }

    #[test]
    fn a_manifest_that_is_a_pipe_is_reported_unread_instead_of_hanging_the_list() {
        let (dir, layout) = rig("pipe");
        write_agent(&layout, "good", GOOD);
        let stuck = layout.agents().join("stuck");
        std::fs::create_dir_all(&stuck).unwrap();
        let path = std::ffi::CString::new(stuck.join(MANIFEST_FILE).display().to_string()).unwrap();
        // SAFETY: mkfifo on a NUL-terminated path this test owns.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0, "the manifest could not be made a pipe");
        let began = std::time::Instant::now();
        let listed = listing(&layout);
        let examined = package_of(&layout, "stuck");
        let faults = faults(&layout);
        let waited = began.elapsed();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(waited < std::time::Duration::from_secs(5), "the list waited on a pipe nobody writes: {waited:?}");
        assert!(listed.agents.iter().any(|agent| agent.name == "good"), "the control failed: the good agent is not listed");
        let unread: Vec<String> = listed.unread.iter().map(|unread| format!("{}: {}", unread.name, unread.why)).collect();
        assert!(listed.unread.iter().any(|unread| unread.name == "stuck" && unread.why.contains("cannot be read")), "{unread:?}");
        assert!(matches!(examined, Package::Unexaminable { .. }), "a pipe manifest was called a package or absent");
        assert!(faults.iter().any(|fault| fault.contains("`stuck`")), "{faults:?}");
    }

    #[test]
    fn a_fault_for_a_manifest_that_does_not_load_names_its_repair_in_the_listings_words() {
        let (dir, layout) = rig("does-not-load");
        write_agent(&layout, "half", "[agent]\nname = \"half\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\nsummary = \"Half.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n");
        let faults = faults(&layout);
        let listed = listing(&layout);
        let _ = std::fs::remove_dir_all(&dir);
        let why = listed
            .unread
            .iter()
            .find(|unread| unread.name == "half")
            .map(|unread| unread.why.clone())
            .unwrap_or_else(|| panic!("the control failed: a manifest with no [identity] loaded"));
        assert!(why.contains("its author must repair it"), "the control failed: the listing names no repair: {why}");
        assert_eq!(faults, vec![why.clone()], "the fault for a manifest that does not load is not the listing's sentence: {faults:?}");
    }

    fn write_agent(layout: &crate::storage::Layout, name: &str, body: &str) {
        let dir = layout.agents().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), body).unwrap();
    }

    const GOOD: &str = "[agent]\nname = \"good\"\nversion = \"1.0.0\"\n\
        license = \"MIT\"\nsummary = \"Fine.\"\n\
        [identity]\nrole = \"works\"\npersona = \"It works.\"\n\
        [memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n";

    #[test]
    fn an_agent_given_no_project_works_in_its_own_folder_and_one_given_a_project_works_there() {
        let (dir, layout) = rig("works-in");
        let asked = dir.join("project");
        std::fs::create_dir_all(&asked).unwrap();
        let unassigned = load("good", GOOD).unwrap();
        assert_eq!(folder_it_works_in(&layout, &unassigned, &asked).unwrap(), own_folder(&layout, "good"));
        assert!(own_folder(&layout, "good").is_dir(), "the own folder it works in was not made");
        assert_eq!(project_confinement(&layout, &unassigned).unwrap().projects, vec![own_folder(&layout, "good").display().to_string()]);
        let mut assigned = load("good", GOOD).unwrap();
        assigned.access.projects = vec![asked.display().to_string()];
        assert_eq!(folder_it_works_in(&layout, &assigned, &asked).unwrap(), asked);
        assert_eq!(project_confinement(&layout, &assigned).unwrap().projects, vec![asked.display().to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_confinement_refuses_another_agents_folder_in_the_manifest_and_overlay() {
        let mut failures = Vec::new();
        for route in ["manifest", "overlay"] {
            let (dir, layout) = rig(&format!("folder-owner-{route}"));
            let own = own_folder(&layout, "good");
            let other = own_folder(&layout, "other");
            std::fs::create_dir_all(own.join("work")).unwrap();
            std::fs::create_dir_all(other.join("work")).unwrap();
            for project in [&own, &own.join("work"), &dir.join("ordinary")] {
                let mut agent = load("good", GOOD).unwrap();
                agent.access.projects = vec![project.display().to_string()];
                assert!(project_confinement(&layout, &agent).is_ok(), "own or ordinary control: {}", project.display());
            }
            for project in [&other, &other.join("work"), &other.join("missing/../work")] {
                let mut agent = load("good", GOOD).unwrap();
                match route {
                    "manifest" => agent.access.projects = vec![project.display().to_string()],
                    _ => {
                        super::super::index::amend_access(&layout, "good", |overlay| {
                            overlay.granted_projects = vec![project.display().to_string()];
                            Ok(())
                        }, crate::storage::perms::Policy::default()).unwrap();
                    }
                }
                let result = project_confinement(&layout, &agent);
                if result.is_ok() { failures.push(format!("{route}: {}", project.display())); }
            }
            let alias = dir.join("folder-alias");
            std::os::unix::fs::symlink(&other, &alias).unwrap();
            let mut agent = load("good", GOOD).unwrap();
            agent.access.projects = vec![alias.display().to_string()];
            if project_confinement(&layout, &agent).is_ok() { failures.push(format!("{route}: folder alias")); }
            std::fs::remove_dir_all(&own).unwrap();
            std::os::unix::fs::symlink(&other, &own).unwrap();
            super::super::index::amend_access(&layout, "good", |overlay| {
                overlay.granted_projects.clear();
                Ok(())
            }, crate::storage::perms::Policy::default()).unwrap();
            for project in [&own, &own.join("work")] {
                let mut agent = load("good", GOOD).unwrap();
                match route {
                    "manifest" => agent.access.projects = vec![project.display().to_string()],
                    _ => {
                        super::super::index::amend_access(&layout, "good", |overlay| {
                            overlay.granted_projects = vec![project.display().to_string()];
                            Ok(())
                        }, crate::storage::perms::Policy::default()).unwrap();
                    }
                }
                if project_confinement(&layout, &agent).is_ok() { failures.push(format!("{route}: own folder links to another agent")); }
            }

            std::fs::remove_dir_all(&dir).unwrap();
        }
        assert!(failures.is_empty(), "another agent's folder was admitted: {failures:?}");
        eprintln!("agent folder ownership: manifest and overlay refusals measured with own and ordinary controls");
    }

    #[test]
    fn a_refused_manifest_is_reported_rather_than_hidden() {
        let (dir, layout) = rig("refused");
        write_agent(&layout, "broken", "[agent]\nname = \"broken\"\n");
        let faults = faults(&layout);
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert!(faults[0].contains("broken"), "{}", faults[0]);
        assert!(installed(&layout).is_empty(), "a broken agent loaded");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_manifest_that_parses_is_not_a_fault() {
        let (dir, layout) = rig("good");
        write_agent(&layout, "good", GOOD);
        assert!(faults(&layout).is_empty());
        assert_eq!(installed(&layout).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_directory_with_no_manifest_is_not_a_fault() {
        let (dir, layout) = rig("nomanifest");
        std::fs::create_dir_all(layout.agents().join("scratch")).unwrap();
        assert!(faults(&layout).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_name_an_agent_may_have_is_the_key_of_its_own_partition() {
        let layout = crate::storage::Layout::at(std::path::Path::new("/tmp/rt"));
        let mut checked = 0;
        for name in [
            "scout", "s", "a1", "repo-triage", "x-y-z", "0", "agent2", "a-1-b",
        ] {
            assert!(
                check_agent_name(name).is_ok(),
                "`{name}` is a name an agent may have"
            );
            checked += 1;
            for other in [
                "scout", "s", "a1", "repo-triage", "x-y-z", "0", "agent2", "a-1-b",
            ] {
                let same = super::super::Partitions::agent_dir(&layout, name)
                    == super::super::Partitions::agent_dir(&layout, other);
                assert_eq!(
                    same,
                    name == other,
                    "`{name}` and `{other}` are different names sharing one memory \
                     partition"
                );
            }
        }
        assert!(checked >= 8, "only {checked} names were checked");

        for refused in ["-scout", "scout-", "-scout-", "-", "--", "---", "-a-"] {
            let why = check_agent_name(refused)
                .expect_err(&format!("`{refused}` is not the key of its own partition"));
            assert!(
                why.contains("hyphen"),
                "`{refused}` is refused for the wrong reason: {why}"
            );
            assert!(
                check_name(refused).is_ok(),
                "`{refused}` is refused by the check a team's name is read through, \
                 which files no memory and has no reason to refuse it"
            );
        }
    }

    #[test]
    fn a_plain_file_beside_the_agents_is_not_an_agent_and_not_a_fault() {
        let (dir, layout) = rig("plainfile");
        write_agent(&layout, "good", GOOD);
        std::fs::write(layout.agents().join(".DS_Store"), "junk").unwrap();
        std::fs::write(layout.agents().join("notes.txt"), "junk").unwrap();
        let faults = faults(&layout);
        assert!(
            faults.is_empty(),
            "a file that is not a package directory was reported as an agent that \
             might be installed: {faults:?}"
        );
        assert_eq!(installed(&layout).len(), 1, "a plain file loaded as an agent");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_agent_disqualifies_itself_and_nothing_else() {
        let (dir, layout) = rig("mixed");
        write_agent(&layout, "good", GOOD);
        write_agent(&layout, "broken", "not toml at all [[[");
        assert_eq!(installed(&layout).len(), 1);
        assert_eq!(faults(&layout).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    const SCOUT: &str = r#"
[agent]
name = "scout"
version = "1.0.0"
summary = "Research specialist"
license = "AGPL-3.0"

[identity]
role = "researcher"
persona = "Scout is a meticulous research agent who validates sources before surfacing claims."

[runtime]
model = "z-ai/glm-5.2"
mode = "deep-reasoning"
skills = ["arxiv-search"]
allowed_tools = ["read", "grep", "WebSearch", "WebFetch", "memory"]
disallowed_tools = ["write", "edit", "bash"]
max_turns = 50
timeout_sec = 300

[memory]
scope = "agent"

[budget]
monthly_cost_limit = 50.00
daily_cost_limit = 5.00

[schedule]
type = "event-driven"

[platforms]
telegram = "@scout_research_bot"

[team]
name = "research-team"
reports_to = "coo"
peers = ["analyst", "writer"]

[access]
projects = ["/home/user/projects/acme-store"]
can_message = ["coo", "analyst"]
can_read_memory = ["project:/home/user/projects/acme-store", "agent:analyst"]
"#;

    #[test]
    fn a_narrowing_written_in_the_wrong_shape_is_refused_rather_than_read_as_none() {
        assert!(load("scout", SCOUT).is_ok(), "the control failed: the fixture manifest does not load");
        for (from, to, field) in [
            (r#"allowed_tools = ["read", "grep", "WebSearch", "WebFetch", "memory"]"#, r#"allowed_tools = "read""#, "runtime.allowed_tools"),
            (r#"disallowed_tools = ["write", "edit", "bash"]"#, r#"disallowed_tools = "bash""#, "runtime.disallowed_tools"),
            (r#"projects = ["/home/user/projects/acme-store"]"#, r#"projects = "/home/user/projects/acme-store""#, "access.projects"),
            (r#"can_message = ["coo", "analyst"]"#, r#"can_message = ["coo", 7]"#, "access.can_message"),
            ("monthly_cost_limit = 50.00", r#"monthly_cost_limit = "50""#, "budget.monthly_cost_limit"),
            ("max_turns = 50", r#"max_turns = "50""#, "runtime.max_turns"),
            ("timeout_sec = 300", "timeout_sec = 300.5", "runtime.timeout_sec"),
            (r#"model = "z-ai/glm-5.2""#, "model = 5", "runtime.model"),
            (r#"telegram = "@scout_research_bot""#, "telegram = 12345", "platforms.telegram"),
        ] {
            assert_eq!(SCOUT.matches(from).count(), 1, "the fixture no longer carries `{from}`");
            let changed = SCOUT.replace(from, to);
            match load("scout", &changed) {
                Err(ManifestError::BadValue { field: named, .. }) => assert_eq!(named, field, "{to}"),
                other => panic!("`{to}` was not refused by name, so it reads as if the manifest said nothing: {other:?}"),
            }
        }
    }

    #[test]
    fn an_agents_tool_policy_is_enforceable_and_matches_the_real_tool_names() {
        let agent = scout();
        assert!(
            agent.runtime.permits_tool("Read"),
            "allowlisted, wrong case"
        );
        assert!(
            agent.runtime.permits_tool("WebSearch"),
            "allowlisted under the name the tool surface actually uses"
        );
        assert!(
            agent.runtime.permits_tool("websearch"),
            "and case does not matter, which is the point of the compare"
        );
        assert!(
            !agent.runtime.permits_tool("web_search"),
            "the snake_case spelling matches nothing, so a tool named that way \
             is denied"
        );
        assert!(!agent.runtime.permits_tool("Write"), "on the denylist");
        assert!(!agent.runtime.permits_tool("Bash"));
        assert!(!agent.runtime.permits_tool("Snapshot"));

        let denied = agent.runtime.refusal("scout", "Bash");
        assert!(denied.contains("disallowed_tools"), "{denied}");
        let unlisted = agent.runtime.refusal("scout", "Snapshot");
        assert!(unlisted.contains("allowed_tools"), "{unlisted}");
    }

    #[test]
    fn an_absent_runtime_allowlist_adds_no_tool_restriction() {
        let runtime = Runtime {
            disallowed_tools: vec!["bash".into()],
            ..Runtime::default()
        };
        assert!(runtime.permits_tool("Read"));
        assert!(!runtime.permits_tool("Bash"));
    }

    #[test]
    fn an_explicitly_empty_runtime_tool_list_refuses_every_tool() {
        let text = without("allowed_tools").replace("[runtime]", "[runtime]\nallowed_tools = []");
        let agent = load("scout", &text).unwrap();
        for tool in ["Read", "Bash", "Write", "WebFetch", "Spawn"] {
            assert!(!agent.runtime.permits_tool(tool), "an explicitly empty tool list permitted {tool}");
        }
        assert_eq!(agent.reach().get("allowed_tools"), Some(&crate::contribution::approval::Grant::Allow(Vec::new())));
    }

    #[test]
    fn opening_an_empty_runtime_tool_list_requires_new_consent() {
        let previous = crate::contribution::approval::Reach::new().allow("allowed_tools", &[]);
        let absent = load("scout", &without("allowed_tools")).unwrap();
        let listed = crate::contribution::approval::Reach::new().allow("allowed_tools", &["Read".into()]);
        for candidate in [absent.reach(), listed] {
            let widened: Vec<_> = candidate.widenings(&previous).into_iter().filter(|change| change.grant == "allowed_tools").collect();
            assert_eq!(widened.len(), 1, "opening an empty tool list did not ask: {widened:?}");
            assert_eq!(widened[0].grant, "allowed_tools");
        }
    }

    #[test]
    fn an_update_that_widens_file_triggers_or_leaves_its_own_folder_asks_again() {
        let manifest = |own_folder_only: bool, tools: &str, paths: &[&str]| {
            let matches: String = paths.iter().map(|path| format!("\n[[triggers.match]]\npath = \"{path}\"\n")).collect();
            let text = SCOUT.replace("[access]\n", &format!("[access]\nown_folder_only = {own_folder_only}\n"));
            load("scout", &format!("{text}\n[triggers]\ntools = {tools}\n{matches}")).unwrap().reach()
        };
        let approved = manifest(true, "[\"Read\"]", &["src/**/*.rs"]);
        let asked = |candidate: &crate::contribution::approval::Reach| candidate.widenings(&approved).into_iter().map(|change| change.grant).collect::<Vec<_>>();
        let quiet: Vec<_> = [manifest(true, "[\"Read\"]", &["src/**/*.rs"]), manifest(true, "[\"Read\"]", &[])].iter().flat_map(asked).collect();
        assert!(quiet.is_empty(), "the control failed: an unchanged or narrowed trigger asked again: {quiet:?}");
        for (what, candidate, grant) in [
            ("a trigger path added", manifest(true, "[\"Read\"]", &["src/**/*.rs", "**"]), "trigger_paths"),
            ("the trigger tools opened to every tool", manifest(true, "[]", &["src/**/*.rs"]), "trigger_tools"),
            ("a trigger tool added", manifest(true, "[\"Grep\", \"Read\"]", &["src/**/*.rs"]), "trigger_tools"),
            ("own_folder_only turned off", manifest(false, "[\"Read\"]", &["src/**/*.rs"]), "works_outside_its_own_folder"),
        ] {
            assert_eq!(asked(&candidate), vec![grant.to_string()], "an agent update with {what} kept its approval");
        }
    }

    #[test]
    fn child_model_changes_require_a_new_approval() {
        use crate::contribution::approval::{Approval, Verdict};
        let root = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&root).unwrap();
        let original = scout();
        let approval = |agent: &Agent| Approval { kind: crate::contribution::Kind::Agent, name: agent.name.clone(), version: agent.version.clone(), trust: None, key: None, reach: agent.reach(), approved_at: String::new() };
        let before = approval(&original);
        before.write(&root).unwrap();
        assert_eq!(crate::contribution::approval::check(&root, &before), Verdict::Continuous);
        let text = SCOUT.replace("[runtime]", "[runtime]\nchild_models = [\"review/model\"]");
        let changed = load("scout", &text).unwrap();
        assert_eq!(changed.runtime.child_models, ["review/model"]);
        assert!(changed.reach().get("child_models").unwrap().render().contains("review/model"));
        std::fs::write(root.join(crate::contribution::FILE), &text).unwrap();
        let after = approval(&changed);
        assert!(matches!(crate::contribution::approval::check(&root, &after), Verdict::Stop(_)), "edited child models remained approved");
        after.write(&root).unwrap();
        assert_eq!(crate::contribution::approval::check(&root, &after), Verdict::Continuous);
        assert!(matches!(crate::contribution::approval::check(&root, &before), Verdict::Stop(_)), "removing child models did not need approval");
        let old = Approval { reach: crate::contribution::approval::Reach::new().scope("model", original.runtime.model.as_deref().unwrap()), ..before.clone() };
        old.write(&root).unwrap();
        assert_eq!(crate::contribution::approval::check(&root, &before), Verdict::Continuous);
        assert!(matches!(crate::contribution::approval::check(&root, &after), Verdict::Stop(_)), "an approval that names no child models silently acquired them from an edited manifest");
        for invalid in ["child_models = \"review/model\"", "child_models = [7]"] {
            let text = SCOUT.replace("[runtime]", &format!("[runtime]\n{invalid}"));
            assert!(load("scout", &text).unwrap_err().to_string().contains("runtime.child_models"));
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    fn scout() -> Agent {
        load("scout", SCOUT).expect("the shipped manifest must parse")
    }

    fn without(line_prefix: &str) -> String {
        SCOUT
            .lines()
            .filter(|line| !line.trim_start().starts_with(line_prefix))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_declared_manifest_parses_field_for_field() {
        let a = scout();
        assert_eq!(a.name, "scout");
        assert_eq!(a.version, "1.0.0");
        assert_eq!(a.summary, "Research specialist");
        assert_eq!(a.license, "AGPL-3.0");
        assert_eq!(a.role, "researcher");
        assert!(a.persona.starts_with("Scout is a meticulous"));
        assert_eq!(a.runtime.model.as_deref(), Some("z-ai/glm-5.2"));
        assert_eq!(a.runtime.mode.as_deref(), Some("deep-reasoning"));
        assert_eq!(a.runtime.max_turns, Some(50));
        assert_eq!(a.runtime.timeout_sec, Some(300));
        assert_eq!(a.budget.monthly_cost_limit, Some(50.00));
        assert_eq!(a.schedule, Schedule::EventDriven);
        assert_eq!(
            a.platforms.identity("telegram"),
            Some("@scout_research_bot")
        );
        assert_eq!(a.team.name.as_deref(), Some("research-team"));
        assert_eq!(a.team.peers, vec!["analyst", "writer"]);
        assert_eq!(
            a.access.projects,
            vec!["/home/user/projects/acme-store"]
        );
        assert_eq!(a.access.can_message, vec!["coo", "analyst"]);
        assert_eq!(a.access.can_read_memory.len(), 2);
    }

    #[test]
    fn every_required_field_is_required() {
        assert!(load("scout", SCOUT).is_ok(), "the control failed: the fixture does not load");
        for field in REQUIRED_IN_AN_AGENT {
            let (table, key) = field.split_once('.').unwrap();
            let stripped = without(key);
            let refused = load("scout", &stripped).expect_err("must be required");
            assert_eq!(
                refused,
                ManifestError::MissingField {
                    dir: "scout".into(),
                    field: format!("{table}.{key}"),
                }
            );
            let said = refused.to_string();
            assert!(
                REQUIRED_IN_AN_AGENT.iter().all(|needed| said.contains(needed)),
                "the refusal for `{field}` does not name every field an agent manifest needs: {said}"
            );
        }
    }

    #[test]
    fn a_name_outside_the_character_class_is_refused() {
        for bad in ["Scout", "scout agent", "scout_agent", ""] {
            let text = SCOUT.replace("name = \"scout\"", &format!("name = \"{bad}\""));
            assert!(
                matches!(
                    load("scout", &text),
                    Err(ManifestError::BadName { .. }) | Err(ManifestError::MissingField { .. })
                ),
                "{bad} should be refused"
            );
        }
        assert!(check_name("scout-2").is_ok());
    }

    #[test]
    fn a_version_that_is_not_semver_is_refused() {
        for bad in ["1.0", "v1.0.0", "1.0.x", "one.two.three"] {
            let text = SCOUT.replace("version = \"1.0.0\"", &format!("version = \"{bad}\""));
            assert!(load("scout", &text).is_err(), "{bad} should be refused");
        }
        for good in ["1.0.0", "0.1.0", "2.13.4", "1.0.0-beta.1", "1.0.0+build5"] {
            assert!(check_semver(good).is_ok(), "{good}");
        }
    }

    #[test]
    fn the_community_attribution_fields_are_optional() {
        assert_eq!(scout().created_by, None);
        let text = SCOUT.replace(
            "license = \"AGPL-3.0\"",
            "license = \"MIT\"\ncreated_by = \"first-party\"\nmodified_by = \"community-dev\"",
        );
        let a = load("scout", &text).unwrap();
        assert_eq!(a.created_by.as_deref(), Some("first-party"));
        assert_eq!(a.modified_by.as_deref(), Some("community-dev"));
    }

    #[test]
    fn an_agent_cannot_be_installed_without_a_persona() {
        let err = load("scout", &without("persona")).unwrap_err();
        assert!(err.to_string().contains("identity.persona"), "{err}");
    }

    #[test]
    fn the_persona_is_what_preloads_beside_memory_md() {
        assert!(scout().preload_persona().starts_with("Scout is"));
    }

    #[test]
    fn a_disallow_beats_an_allow() {
        let r = scout().runtime;
        assert!(r.permits_tool("read"));
        assert!(!r.permits_tool("bash"));
        assert!(!r.permits_tool("web_socket"));
        assert!(r.permits_tool("Read"));
        assert!(!r.permits_tool("Bash"));
    }

    #[test]
    fn an_absent_runtime_allowlist_still_holds_the_denylist() {
        let r = Runtime {
            disallowed_tools: vec!["bash".into()],
            ..Runtime::default()
        };
        assert!(r.permits_tool("read"));
        assert!(!r.permits_tool("bash"));
    }

    #[test]
    fn a_tool_in_both_lists_is_refused_at_load() {
        let text = SCOUT.replace(
            "disallowed_tools = [\"write\", \"edit\", \"bash\"]",
            "disallowed_tools = [\"write\", \"edit\", \"bash\", \"read\"]",
        );
        assert_eq!(
            load("scout", &text).unwrap_err(),
            ManifestError::ContradictoryTools {
                dir: "scout".into(),
                tools: vec!["read".into()],
            }
        );
    }

    #[test]
    fn an_absent_model_or_mode_is_a_declared_default() {
        let text = without("model").replace("mode = \"deep-reasoning\"", "");
        let a = load("scout", &text).unwrap();
        assert_eq!(a.runtime.declared_model(), None);
        assert!(a.runtime.modeless());
    }

    #[test]
    fn max_concurrent_sessions_defaults_to_three() {
        assert_eq!(scout().runtime.max_concurrent_sessions, 3);
        assert_eq!(
            DEFAULT_MAX_CONCURRENT_SESSIONS,
            super::super::lifecycle::DEFAULT_MAX_CONCURRENT_SESSIONS
        );
    }

    #[test]
    fn max_concurrent_sessions_below_one_is_refused() {
        for bad in [0, -1] {
            let text = SCOUT.replace(
                "max_turns = 50",
                &format!("max_turns = 50\nmax_concurrent_sessions = {bad}"),
            );
            let err = load("scout", &text).unwrap_err();
            assert!(err.to_string().contains(">= 1"), "{err}");
        }
    }

    #[test]
    fn a_turn_or_time_limit_below_one_is_refused_not_read_as_no_limit() {
        for (key, bad) in [
            ("max_turns", "0"),
            ("max_turns", "-1"),
            ("max_turns", "4294967296"),
            ("timeout_sec", "0"),
            ("timeout_sec", "-1"),
        ] {
            let text = SCOUT
                .replace("max_turns = 50\n", "")
                .replace("timeout_sec = 300\n", "")
                .replace("[runtime]\n", &format!("[runtime]\n{key} = {bad}\n"));
            let err = load("scout", &text).unwrap_err();
            assert!(err.to_string().contains(&format!("runtime.{key}")), "{key}={bad}: {err}");
        }
    }

    #[test]
    fn the_memory_scope_is_a_declaration_and_not_a_choice() {
        for bad in ["project", "global", "session"] {
            let text = SCOUT.replace("scope = \"agent\"", &format!("scope = \"{bad}\""));
            let err = load("scout", &text).unwrap_err();
            assert!(err.to_string().contains("memory.scope"), "{err}");
        }
    }

    #[test]
    fn a_half_filled_runtime_key_reads_as_absent() {
        let mut runtime = scout().runtime;
        runtime.model = Some(String::new());
        runtime.mode = Some("   ".into());
        assert_eq!(runtime.declared_model(), None);
        assert!(runtime.modeless());
        assert_eq!(runtime.declared_mode(), None);

        let named = scout().runtime;
        assert_eq!(named.declared_model(), Some("z-ai/glm-5.2"));
    }

    #[test]
    fn a_budget_is_enforceable_only_where_the_provider_reports_cost() {
        let budget = scout().budget;
        assert_eq!(budget.enforcement("openai_compat", "openrouter"), BudgetEnforcement::Enforced);
        for (adapter, silent) in [("anthropic", "anthropic"), ("google_gemini", "google"), ("openai_compat", "openai"), ("openai_compat", "deepseek")] {
            assert!(
                matches!(budget.enforcement(adapter, silent), BudgetEnforcement::Unenforceable { .. }),
                "a limit is called enforced on `{silent}`, whose responses carry no cost"
            );
        }
        let BudgetEnforcement::Unenforceable { warning } =
            budget.enforcement("openai_compat", "custom")
        else {
            panic!("an endpoint that may report no cost was called enforced");
        };
        assert!(warning.contains("holds only on answers that carry one"), "{warning}");
        let BudgetEnforcement::Unenforceable { warning } =
            budget.enforcement("openai_compat", "openai")
        else {
            panic!("a provider that reports no cost was called enforced");
        };
        assert!(warning.contains("cannot be enforced"), "{warning}");
    }

    #[test]
    fn a_self_hosted_backend_has_no_api_cost_to_limit() {
        assert_eq!(
            scout().budget.enforcement("llama_cpp", "llamacpp"),
            BudgetEnforcement::NoLimit
        );
    }

    #[test]
    fn an_absent_budget_means_no_enforcement() {
        assert_eq!(
            Budget::default().enforcement("openai_compat", "custom"),
            BudgetEnforcement::NoLimit
        );
    }

    #[test]
    fn a_limit_trips_on_reported_spend() {
        let budget = scout().budget;
        assert_eq!(
            budget.exceeded(Some(5.00), Some(10.0)),
            Some("daily_cost_limit")
        );
        assert_eq!(
            budget.exceeded(Some(1.00), Some(50.01)),
            Some("monthly_cost_limit")
        );
        assert_eq!(budget.exceeded(Some(1.00), Some(10.0)), None);
    }

    #[test]
    fn an_unreported_spend_neither_breaches_a_limit_nor_clears_one() {
        let budget = scout().budget;
        assert_eq!(budget.exceeded(None, None), None);
        assert_eq!(
            budget.exceeded(None, Some(60.0)),
            Some("monthly_cost_limit")
        );
    }

    #[test]
    fn an_integer_limit_is_the_same_money_as_a_decimal_one() {
        let text = SCOUT.replace("monthly_cost_limit = 50.00", "monthly_cost_limit = 50");
        assert_eq!(
            load("scout", &text).unwrap().budget.monthly_cost_limit,
            Some(50.0)
        );
    }

    #[test]
    fn a_cron_schedule_with_no_expression_is_refused_by_name() {
        let text = SCOUT.replace("type = \"event-driven\"", "type = \"cron\"");
        let err = load("scout", &text).unwrap_err();
        assert!(err.to_string().contains("silently never run"), "{err}");
    }

    #[test]
    fn a_cron_expression_that_parses_nowhere_is_refused() {
        let text = SCOUT.replace(
            "type = \"event-driven\"",
            "type = \"cron\"\ncron = \"0 99 * * *\"",
        );
        let err = load("scout", &text).unwrap_err();
        assert!(err.to_string().contains("not a valid five-field"), "{err}");
    }

    #[test]
    fn a_cron_agent_carries_its_expression() {
        let text = SCOUT.replace(
            "type = \"event-driven\"",
            "type = \"both\"\ncron = \"0 9 * * 1-5\"",
        );
        let a = load("scout", &text).unwrap();
        assert_eq!(a.schedule.cron_expression(), Some("0 9 * * 1-5"));
        assert!(matches!(
            a.schedule,
            crate::agents::schedule::Schedule::Both { .. }
        ));
    }

    #[test]
    fn an_unknown_schedule_type_names_the_three_that_exist() {
        let text = SCOUT.replace("type = \"event-driven\"", "type = \"whenever\"");
        let err = load("scout", &text).unwrap_err();
        assert!(
            err.to_string().contains("event-driven, cron, both"),
            "{err}"
        );
    }

    #[test]
    fn a_telegram_username_must_look_like_one() {
        for bad in ["scout_bot", "@scout bot", "@scout-bot", "@"] {
            let text = SCOUT.replace("@scout_research_bot", bad);
            assert!(load("scout", &text).is_err(), "{bad} should be refused");
        }
        assert!(check_platform_identity("telegram", "@scout_research_bot").is_ok());
    }

    #[test]
    fn a_slack_identity_must_be_a_bot_user_id_and_not_a_bot_id() {
        assert!(check_platform_identity("slack", "U0BOTSELF").is_ok());
        assert!(check_platform_identity("slack", "W012ABC345").is_ok());

        let bot_id = check_platform_identity("slack", "B0123456").unwrap_err();
        assert!(bot_id.contains("bot_id"), "{bot_id}");
        assert!(bot_id.contains("auth.test"), "{bot_id}");

        assert!(check_platform_identity("slack", "").is_err());
        assert!(check_platform_identity("slack", "test-1111-2222-abcdef").is_err());
        assert!(check_platform_identity("slack", "U0botself").is_err());
        assert!(check_platform_identity("slack", "1234567890").is_err());
    }

    #[test]
    fn a_discord_application_id_must_not_be_empty() {
        assert!(check_platform_identity("discord", "").is_err());
        assert!(check_platform_identity("discord", "scout_bot").is_ok());
    }

    #[test]
    fn a_platform_the_daemon_does_not_know_yet_is_not_an_error() {
        assert!(check_platform_identity("matrix", "@scout:example.org").is_ok());
    }

    #[test]
    fn the_platforms_section_is_optional_in_full() {
        let text = without("telegram");
        let a = load("scout", &text).unwrap();
        assert!(a.platforms.is_empty());
    }

    #[test]
    fn a_bot_token_has_no_home_in_the_manifest() {
        let a = scout();
        for (_, identity) in &a.platforms.identities {
            assert!(!identity.contains(':'), "{identity} looks like a token");
        }
    }

    #[test]
    fn a_lone_worker_needs_no_team() {
        let text = SCOUT
            .replace("name = \"research-team\"", "")
            .replace("reports_to = \"coo\"", "")
            .replace("peers = [\"analyst\", \"writer\"]", "");
        assert_eq!(load("scout", &text).unwrap().team, TeamRef::default());
    }

    #[test]
    fn access_defaults_are_restrictive_when_the_section_is_absent() {
        let text = SCOUT
            .replace("projects = [\"/home/user/projects/acme-store\"]", "")
            .replace("can_message = [\"coo\", \"analyst\"]", "")
            .replace(
                "can_read_memory = [\"project:/home/user/projects/acme-store\", \"agent:analyst\"]",
                "",
            );
        let a = load("scout", &text).unwrap();
        assert_eq!(a.access, Access::default());
        let compartment = a.compartment();
        assert!(
            compartment
                .may_access_project(&super::super::access::Actor::agent("scout"), "anything")
                .is_err()
        );
    }

    #[test]
    fn a_memory_grant_must_name_its_kind() {
        let text = SCOUT.replace("\"agent:analyst\"", "\"analyst\"");
        let err = load("scout", &text).unwrap_err();
        assert!(err.to_string().contains("project:<full path>"), "{err}");
    }

    #[test]
    fn a_bundle_dependency_names_a_known_companion_type() {
        let text = format!(
            "{SCOUT}\n[bundle]\ndependencies = [\"skill:arxiv-search@^1.0\", \"mode:deep-reasoning@^1.0\"]\n"
        );
        assert_eq!(load("scout", &text).unwrap().bundle.dependencies.len(), 2);
    }

    #[test]
    fn an_unknown_dependency_type_is_refused() {
        let text = format!("{SCOUT}\n[bundle]\ndependencies = [\"agent:analyst@^1.0\"]\n");
        let err = load("scout", &text).unwrap_err();
        assert!(
            err.to_string().contains("skill:, mode:, mcp: or plugin:"),
            "{err}"
        );
    }

    #[test]
    fn a_platform_identity_is_refused_with_its_own_platforms_rule() {
        for (platform, identity, rule) in [
            ("slack", "B0123ABC", "`user_id` from auth.test rather than the `bot_id`"),
            ("slack", "U01abc", "upper-case letters and digits only"),
            ("telegram", "scout_bot", "must start with `@`"),
        ] {
            let text = SCOUT.replace(
                "telegram = \"@scout_research_bot\"",
                &format!("{platform} = \"{identity}\""),
            );
            let err = load("scout", &text).unwrap_err().to_string();
            assert!(err.contains(rule), "{platform} {identity}: {err}");
            if platform == "slack" {
                assert!(!err.contains("Telegram"), "{err}");
            }
        }
    }

    #[test]
    fn a_license_must_be_osi_approved_and_is_read_as_an_spdx_expression() {
        for fine in ["AGPL-3.0", "AGPL-3.0-only", "GPL-3.0-or-later", "MIT OR Apache-2.0", "(MIT AND Zlib)", "GPL-2.0-or-later WITH Classpath-exception-2.0", "Apache-2.0 WITH LLVM-exception OR MIT"] {
            assert_eq!(not_osi_approved(fine), None, "{fine}");
        }
        for (refused, named) in [
            ("Proprietary", "Proprietary"),
            ("CC0-1.0", "CC0-1.0"),
            ("MIT OR Commercial", "Commercial"),
            ("", ""),
            ("MIT AND", "MIT AND"),
            ("(MIT", "(MIT"),
            ("MIT Apache-2.0", "MIT Apache-2.0"),
            ("OR MIT", "OR MIT"),
            ("MIT) OR (Zlib", "MIT) OR (Zlib"),
            ("MIT WITH", "MIT WITH"),
            ("WITH Classpath-exception-2.0", "WITH Classpath-exception-2.0"),
            ("Proprietary WITH Classpath-exception-2.0", "Proprietary"),
        ] {
            assert_eq!(not_osi_approved(refused), Some(named.to_string()), "{refused}");
        }
        let text = SCOUT.replace("license = \"AGPL-3.0\"", "license = \"Proprietary\"");
        assert_ne!(text, SCOUT, "the fixture's license line moved");
        let err = load("scout", &text).unwrap_err().to_string();
        assert!(err.contains("agent.license") && err.contains("OSI-approved"), "{err}");
    }

    #[test]
    fn reference_models_are_kept_and_a_pathfinder_is_refused() {
        let text = format!("{SCOUT}\n[evals]\nreference_models = [\"qwen-class\", \"glm-class\"]\n");
        assert_eq!(load("scout", &text).unwrap().reference_models, vec!["qwen-class", "glm-class"]);
        let text = format!("{SCOUT}\n[evals]\nreference_models = [\"pathfinder-3b\"]\n");
        let err = load("scout", &text).unwrap_err();
        assert!(err.to_string().contains("evals.reference_models"), "{err}");
    }

    #[test]
    fn a_dependency_range_that_is_not_a_range_is_refused() {
        for range in ["banana", ">=nine", ""] {
            let text = format!("{SCOUT}\n[bundle]\ndependencies = [\"skill:arxiv-search@{range}\"]\n");
            let err = load("scout", &text).unwrap_err();
            assert!(err.to_string().contains("<semver-range>"), "{range}: {err}");
        }
    }

    #[test]
    fn an_agent_cannot_disable_a_daemon_safety_hook() {
        let keys: Vec<&str> = crate::hooks::HOOKS.iter().filter(|hook| hook.daemon_safety).map(|hook| hook.key).collect();
        assert!(keys.contains(&"secret_redactor"), "the control failed: no daemon safety hook has a key");
        for hook in crate::hooks::DAEMON_SAFETY_NAMES.iter().chain(keys.iter()) {
            let text = format!("{SCOUT}\n[hooks]\ndisabled = [\"{hook}\"]\n");
            assert_eq!(
                load("scout", &text).unwrap_err(),
                ManifestError::DisablesSafetyHook {
                    dir: "scout".into(),
                    hook: (*hook).to_string(),
                }
            );
        }
    }

    #[test]
    fn an_agent_scoped_hook_may_be_disabled() {
        let text =
            format!("{SCOUT}\n[hooks]\nenabled = [\"my-linter\"]\ndisabled = [\"noisy-hook\"]\n");
        let a = load("scout", &text).unwrap();
        assert_eq!(a.hooks.enabled, vec!["my-linter"]);
        assert_eq!(a.hooks.disabled, vec!["noisy-hook"]);
    }

    #[test]
    fn file_triggers_use_the_skill_trigger_format() {
        let text = format!(
            "{SCOUT}\n[triggers]\ntools = [\"Read\"]\n\n[[triggers.match]]\npath = \"src/**/*.rs\"\n"
        );
        let a = load("scout", &text).unwrap();
        assert!(a.triggers.matches("Read", "src/main.rs"));
        assert!(!a.triggers.matches("Grep", "src/main.rs"));
    }

    #[test]
    fn a_permissions_section_is_refused_rather_than_ignored() {
        let text = format!("{SCOUT}\n[permissions]\nfilesystem = \"all\"\n");
        assert_eq!(
            load("scout", &text).unwrap_err(),
            ManifestError::HasPermissionsSection {
                dir: "scout".into()
            }
        );
    }

    #[test]
    fn a_manifest_that_is_not_toml_is_refused_with_the_reason() {
        let err = load("scout", "[agent\nname =").unwrap_err();
        assert!(matches!(err, ManifestError::Syntax { .. }));
        assert!(err.to_string().contains("not loaded"));
    }

    #[test]
    fn an_agent_installs_beside_modes_and_skills() {
        let layout = crate::storage::Layout::at(std::path::Path::new("/home/user/.resolute"));
        let installed = install_dir(&layout, "scout").expect("an agent directory");
        assert!(
            installed.ends_with("agents/scout"),
            "{}",
            installed.display()
        );
        assert_ne!(
            installed,
            super::super::Partitions::agent_dir(&layout, "scout")
        );
    }
}

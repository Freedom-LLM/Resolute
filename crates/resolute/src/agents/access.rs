use super::team::OPERATOR;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Actor {
    Agent(String),
    Operator,
}

impl Actor {
    pub fn agent(name: &str) -> Actor {
        if name == OPERATOR {
            Actor::Operator
        } else {
            Actor::Agent(name.to_string())
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Actor::Agent(name) => name,
            Actor::Operator => OPERATOR,
        }
    }

    pub fn is_operator(&self) -> bool {
        matches!(self, Actor::Operator)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryGrant {
    Project(String),
    Agent(String),
}

impl MemoryGrant {
    pub fn parse(raw: &str) -> Option<MemoryGrant> {
        match raw.split_once(':') {
            Some(("project", name)) if !name.is_empty() => {
                Some(MemoryGrant::Project(name.to_string()))
            }
            Some(("agent", name)) if !name.is_empty() => Some(MemoryGrant::Agent(name.to_string())),
            _ => None,
        }
    }

    pub fn to_entry(&self) -> String {
        match self {
            MemoryGrant::Project(name) => format!("project:{name}"),
            MemoryGrant::Agent(name) => format!("agent:{name}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryTarget {
    Project(String),
    Agent(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Access {
    pub projects: Vec<String>,
    pub can_message: Vec<String>,
    pub can_read_memory: Vec<MemoryGrant>,
    pub own_folder_only: bool,
    pub home_devices: bool,
    pub shared_memory: bool,
}

pub fn reads_the_shared_shelf(layout: &crate::storage::Layout, agent: Option<&str>) -> bool {
    let Some(name) = agent else { return true };
    super::builtin::agent(layout, name).is_some_and(|parsed| super::identity::effective_access(layout, &parsed).is_ok_and(|access| access.shared_memory))
}

pub fn home_devices_refused(layout: &crate::storage::Layout, agent: Option<&str>, tool: &str) -> Option<String> {
    let name = agent?;
    if name.trim().is_empty() {
        return Some(format!("the session has an empty agent identity, so `{tool}` was not called. Start a session with an installed agent or explicitly as the operator."));
    }
    let Some(parsed) = super::builtin::agent(layout, name) else {
        return Some(format!(
            "this session runs as `{name}`, which is no longer installed, so whether it may use home devices \
             cannot be told and `{tool}` was not called."
        ));
    };
    match super::identity::effective_access(layout, &parsed) {
        Ok(access) if access.home_devices => None,
        Ok(_) => Some(format!(
            "`{name}` has no home devices, so `{tool}` was not called. \
             `resolute agent access grant {name} --home-devices` gives it them."
        )),
        Err(why) => Some(format!("whether `{name}` may use home devices cannot be read ({why}), so `{tool}` was not called.")),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Denied {
    pub agent: String,
    pub reason: String,
}

impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Agent `{}` denied: {}", self.agent, self.reason)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Compartment {
    pub agent: String,
    pub access: Access,
}

impl Compartment {
    pub fn new(agent: &str, access: Access) -> Compartment {
        Compartment {
            agent: agent.to_string(),
            access,
        }
    }

    pub fn may_access_project(&self, actor: &Actor, project: &str) -> Result<(), Denied> {
        if actor.is_operator() {
            return Ok(());
        }
        if self
            .access
            .projects
            .iter()
            .any(|p| same_project(p, project))
        {
            return Ok(());
        }
        Err(self.deny(format!(
            "{} Project `{project}` is not in its assigned projects, and absent \
             entries default to deny.",
            project_refusal(&self.agent, project)
        )))
    }

    pub fn may_read_memory(&self, actor: &Actor, target: &MemoryTarget) -> Result<(), Denied> {
        if actor.is_operator() {
            return Ok(());
        }
        match target {
            MemoryTarget::Agent(name) if *name == self.agent => Ok(()),
            MemoryTarget::Agent(name) => {
                if self
                    .access
                    .can_read_memory
                    .iter()
                    .any(|g| matches!(g, MemoryGrant::Agent(granted) if granted == name))
                {
                    Ok(())
                } else {
                    Err(self.deny(format!(
                        "cannot read agent `{name}` memory. The default is isolation; an explicit \
                         `agent:{name}` grant is required."
                    )))
                }
            }
            MemoryTarget::Project(name) => {
                let assigned = self.access.projects.iter().any(|p| same_project(p, name));
                let granted = self.access.can_read_memory.iter().any(
                    |g| matches!(g, MemoryGrant::Project(granted) if same_project(granted, name)),
                );
                if assigned || granted {
                    Ok(())
                } else {
                    Err(self.deny(format!(
                        "cannot read project `{name}` memory. It is neither an assigned project \
                         nor an explicit `project:{name}` grant."
                    )))
                }
            }
        }
    }

    fn deny(&self, reason: String) -> Denied {
        Denied {
            agent: self.agent.clone(),
            reason,
        }
    }
}

pub const TOOL_RESTRICTION_IS_A_FLOOR: &str = "An agent's allowed_tools narrows what it may call and never widens it. Every call still runs \
     the full permission pipeline: sandbox, auto-classifier, catastrophic detector, grant prompts.";

pub fn project_refusal(agent: &str, project: &str) -> String {
    format!("Agent {agent} not authorized for project {project}.")
}

pub const PROJECTS_ARE_FULL_PATHS: &str = "An agent's assigned projects are matched on the full path. Two projects can share a folder \
     name; they cannot share a path.";

pub fn check_project_entry(entry: &str) -> Result<(), String> {
    if entry.trim().is_empty() {
        return Err(
            "an empty entry in `[access] projects`. Remove it, or write the project's \
                    full path."
                .to_string(),
        );
    }
    if !std::path::Path::new(entry).is_absolute() {
        return Err(format!(
            "`{entry}` in `[access] projects` is not a full path. {PROJECTS_ARE_FULL_PATHS} Write \
             it as an absolute path, for example /home/you/work/{}",
            std::path::Path::new(entry)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| entry.to_string())
        ));
    }
    Ok(())
}

pub fn normalize_project(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|last| *last != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    if absolute {
        format!("/{joined}")
    } else {
        joined
    }
}

pub fn same_project(entry: &str, project_path: &str) -> bool {
    normalize_project(entry) == normalize_project(project_path)
}

pub static PIPELINE_ORDER: &[&str] = &[
    "Agent access check: is the tool in allowed_tools, is the project authorized",
    "Sandbox: filesystem paths, network, exec",
    "Auto-classifier: action class",
    "Catastrophic detector: Layer 2",
    "Grant prompt: if write-class and no standing or session grant",
];

pub fn preloaded(compartment: &Compartment, target: &MemoryTarget) -> bool {
    match target {
        MemoryTarget::Agent(name) => *name == compartment.agent,
        MemoryTarget::Project(name) => compartment
            .access
            .projects
            .iter()
            .any(|p| same_project(p, name)),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Overlay {
    pub granted_projects: Vec<String>,
    pub revoked_projects: Vec<String>,
    pub granted_can_message: Vec<String>,
    pub revoked_can_message: Vec<String>,
    pub home_devices: Option<bool>,
    pub shared_memory: Option<bool>,
}

impl Overlay {
    pub fn apply(&self, base: &Access) -> Access {
        let combine = |base: &[String],
                       granted: &[String],
                       revoked: &[String],
                       same: fn(&str, &str) -> bool|
         -> Vec<String> {
            let mut out: Vec<String> = base.to_vec();
            for name in granted {
                if !out.iter().any(|held| same(held, name)) {
                    out.push(name.clone());
                }
            }
            out.retain(|name| !revoked.iter().any(|gone| same(gone, name)));
            out
        };
        Access {
            projects: combine(
                &base.projects,
                &self.granted_projects,
                &self.revoked_projects,
                same_project,
            ),
            can_message: combine(
                &base.can_message,
                &self.granted_can_message,
                &self.revoked_can_message,
                str::eq,
            ),
            can_read_memory: base.can_read_memory.clone(),
            own_folder_only: base.own_folder_only,
            home_devices: self.home_devices.unwrap_or(base.home_devices),
            shared_memory: self.shared_memory.unwrap_or(false),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    Daily,
    Monthly,
}

impl Period {
    pub fn as_str(self) -> &'static str {
        match self {
            Period::Daily => "daily",
            Period::Monthly => "monthly",
        }
    }
}

pub fn budget_message(period: Period) -> String {
    format!(
        "Budget limit reached ({}). All sessions are paused; the operator can lift the limit.",
        period.as_str()
    )
}

pub fn budget_message_lines(message: &str) -> String {
    message.replace(". ", ".\n")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BudgetVerdict {
    Proceed,
    PauseAllSessions { period: Period, message: String },
}

pub fn budget_check(
    limit: Option<f64>,
    spent_this_period: Option<f64>,
    projected_turn_cost: Option<f64>,
    period: Period,
) -> BudgetVerdict {
    let (Some(limit), Some(spent), Some(projected)) =
        (limit, spent_this_period, projected_turn_cost)
    else {
        return BudgetVerdict::Proceed;
    };
    if spent + projected > limit {
        BudgetVerdict::PauseAllSessions {
            period,
            message: budget_message(period),
        }
    } else {
        BudgetVerdict::Proceed
    }
}

pub fn budget_pause_state() -> crate::session::state::State {
    crate::session::state::State::WaitingUserInput
}

pub fn budgeted(layout: &crate::storage::Layout, name: &str) -> Result<Option<(String, super::identity::Budget)>, String> {
    match name == crate::daemon::platforms::THE_OWN_AGENT {
        true => crate::config::load_for_the_daemon(layout.root())
            .map(|config| Some((name.to_string(), crate::daemon::platforms::the_chat_limits(Some(&config)))))
            .map_err(|err| crate::daemon::platforms::chat_limits_unreadable(&err.to_string())),
        false => Ok(super::builtin::agent(layout, name).map(|agent| (agent.name, agent.budget))),
    }
}

fn breached_period(
    layout: &crate::storage::Layout,
    agent: &super::identity::Agent,
    accrued: Option<f64>,
) -> Result<Option<Period>, String> {
    breached_period_of(layout, &agent.name, &agent.budget, accrued)
}

fn breached_period_of(
    layout: &crate::storage::Layout,
    name: &str,
    budget: &super::identity::Budget,
    accrued: Option<f64>,
) -> Result<Option<Period>, String> {
    let agent = Named { name, budget };
    if !agent.budget.declared() {
        return Ok(None);
    }
    let now = crate::events::clock::now_iso8601();
    let record = super::index::row_of(layout, agent.name)?;

    let effective = super::identity::Budget {
        daily_cost_limit: effective_limit(
            agent.budget.daily_cost_limit,
            record.spend.override_for(Period::Daily, &now),
        ),
        monthly_cost_limit: effective_limit(
            agent.budget.monthly_cost_limit,
            record.spend.override_for(Period::Monthly, &now),
        ),
    };
    let spent = accrued.unwrap_or(0.0);
    let Some(breached) = effective.exceeded(
        Some(record.spend.today(&now) + spent),
        Some(record.spend.this_month(&now) + spent),
    ) else {
        return Ok(None);
    };
    let period = if breached == "daily_cost_limit" {
        Period::Daily
    } else {
        Period::Monthly
    };
    Ok(Some(period))
}

#[derive(Debug, PartialEq)]
pub enum Spending {
    Within,
    Over(String),
    Unreadable(String),
}

impl Spending {
    pub fn stops_the_session(&self) -> Option<&str> {
        match self {
            Spending::Within => None,
            Spending::Over(message) | Spending::Unreadable(message) => Some(message),
        }
    }

    pub fn recorded_cause(&self) -> crate::session::state::Reason {
        match self {
            Spending::Within | Spending::Over(_) => crate::session::state::Reason::ResourceLimit,
            Spending::Unreadable(_) => crate::session::state::Reason::Error,
        }
    }
}

struct InFlight {
    agent: String,
    call: u64,
    estimate: Option<f64>,
    taken_on: std::thread::ThreadId,
}

#[derive(Default)]
struct CallsInFlight {
    held: Vec<InFlight>,
    #[cfg(test)]
    waiting: std::collections::HashMap<String, usize>,
    largest_call: std::collections::HashMap<(String, String), f64>,
    next: u64,
}

fn calls_in_flight() -> &'static (std::sync::Mutex<CallsInFlight>, std::sync::Condvar) {
    static IN_FLIGHT: std::sync::OnceLock<(std::sync::Mutex<CallsInFlight>, std::sync::Condvar)> = std::sync::OnceLock::new();
    IN_FLIGHT.get_or_init(Default::default)
}

#[cfg(test)]
pub(crate) fn call_counts_for(agent: &str) -> (usize, usize) {
    let (table, _) = calls_in_flight();
    let table = table.lock().unwrap_or_else(|e| e.into_inner());
    (table.held.iter().filter(|call| call.agent == agent).count(), table.waiting.get(agent).copied().unwrap_or(0))
}

#[derive(Debug)]
pub struct HeldCall {
    call: u64,
}

impl Drop for HeldCall {
    fn drop(&mut self) {
        let (table, released) = calls_in_flight();
        table.lock().unwrap_or_else(|e| e.into_inner()).held.retain(|held| held.call != self.call);
        released.notify_all();
    }
}

#[derive(Debug)]
pub enum Holding {
    Held(HeldCall),
    Unlimited,
    Over(String),
    GaveUp,
}

pub fn note_a_call_cost(agent: &str, model: &str, cost: f64) {
    let (table, _) = calls_in_flight();
    let mut table = table.lock().unwrap_or_else(|e| e.into_inner());
    let largest = table.largest_call.entry((agent.to_string(), model.to_string())).or_insert(0.0);
    *largest = largest.max(cost);
}

struct OwnedNamed {
    name: String,
    budget: super::identity::Budget,
}

struct Named<'a> {
    name: &'a str,
    budget: &'a super::identity::Budget,
}

pub fn the_chat_over_its_limit(layout: &crate::storage::Layout, accrued: Option<f64>) -> Spending {
    let (name, budget) = match budgeted(layout, crate::daemon::platforms::THE_OWN_AGENT) {
        Ok(Some(held)) => held,
        Ok(None) => return Spending::Within,
        Err(why) => return Spending::Unreadable(why),
    };
    match breached_period_of(layout, &name, &budget, accrued) {
        Ok(None) => Spending::Within,
        Ok(Some(period)) => Spending::Over(crate::daemon::platforms::chat_over_its_limit(period)),
        Err(why) => Spending::Unreadable(unreadable_spend("the install's own agent", &why)),
    }
}

pub fn hold_a_call(
    layout: &crate::storage::Layout,
    agent_name: &str,
    model: &str,
    still_wanted: impl Fn() -> bool,
) -> Holding {
    let (name, budget) = match budgeted(layout, agent_name) {
        Ok(Some(held)) => held,
        Ok(None) => return Holding::Unlimited,
        Err(why) => return Holding::Over(why),
    };
    let agent = OwnedNamed { name, budget };
    if !agent.budget.declared() {
        return Holding::Unlimited;
    }
    let (table, released) = calls_in_flight();
    let mut held = table.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let here = std::thread::current().id();
        let theirs: Vec<Option<f64>> = held.held.iter().filter(|call| call.agent == agent.name && call.taken_on != here).map(|call| call.estimate).collect();
        let a_cost_nobody_knows = theirs.iter().any(Option::is_none);
        let others: f64 = theirs.iter().flatten().sum();
        match breached_period_of(layout, &agent.name, &agent.budget, None) {
            Err(why) => return Holding::Over(unreadable_spend(&agent.name, &why)),
            Ok(Some(period)) => return Holding::Over(budget_message(period)),
            Ok(None) => {}
        }
        let room_for_others = !a_cost_nobody_knows && match breached_period_of(layout, &agent.name, &agent.budget, Some(others)) {
            Err(why) => return Holding::Over(unreadable_spend(&agent.name, &why)),
            Ok(breached) => breached.is_none(),
        };
        if room_for_others {
            held.next += 1;
            let call = held.next;
            let estimate = held.largest_call.get(&(agent.name.clone(), model.to_string())).copied();
            held.held.push(InFlight { agent: agent.name.clone(), call, estimate, taken_on: here });
            return Holding::Held(HeldCall { call });
        }
        if !still_wanted() {
            return Holding::GaveUp;
        }
        #[cfg(test)]
        { *held.waiting.entry(agent.name.clone()).or_default() += 1; }
        held = released.wait_timeout(held, std::time::Duration::from_millis(250)).unwrap_or_else(|e| e.into_inner()).0;
        #[cfg(test)]
        { *held.waiting.get_mut(&agent.name).unwrap() -= 1; }
    }
}

pub fn over_limit(
    layout: &crate::storage::Layout,
    agent: &super::identity::Agent,
    accrued: Option<f64>,
) -> Spending {
    match breached_period(layout, agent, accrued) {
        Ok(None) => Spending::Within,
        Ok(Some(period)) => Spending::Over(budget_message(period)),
        Err(why) => Spending::Unreadable(unreadable_spend(&agent.name, &why)),
    }
}

fn unreadable_spend(agent: &str, why: &str) -> String {
    format!(
        "What `{agent}` has spent cannot be read, so it cannot be shown to be within \
         its limit. {why} The owner must preserve and repair the spend record before retrying. The manual explains spend-limit repair under \"When a session or worker cannot start\"."
    )
}

pub fn budget_alarm(period: Period, agent: &str) -> String {
    format!(
        "`{agent}` is over its {} cost limit, so the wake was not acted on. \
         The alarm is never budgeted; the agent's response is. \
         The owner may deliberately raise this period's allowance with `resolute agent budget override {agent} --amount <dollars>`. The manual explains spend-limit repair under \"When a session or worker cannot start\".",
        period.as_str()
    )
}

pub fn over_limit_alarm(
    layout: &crate::storage::Layout,
    agent: &super::identity::Agent,
    accrued: Option<f64>,
) -> Spending {
    match breached_period(layout, agent, accrued) {
        Ok(None) => Spending::Within,
        Ok(Some(period)) => Spending::Over(budget_alarm(period, &agent.name)),
        Err(why) => Spending::Unreadable(unreadable_spend(&agent.name, &why)),
    }
}

pub fn effective_limit(limit: Option<f64>, override_amount: Option<f64>) -> Option<f64> {
    match (limit, override_amount) {
        (Some(limit), Some(extra)) => Some(limit + extra),
        (limit, _) => limit,
    }
}

pub fn override_survives_period_reset() -> bool {
    false
}

pub static INSTALL_STEPS: &[&str] = &[
    "Parse the agent manifest and validate all required fields",
    "Check [access] scopes: warn, not error, if a referenced project or agent does not exist yet",
    "Check [bundle] dependencies, each through its own trust, permission and signing pipeline",
    "Check [platforms] bot identities; the token is not checked at install",
    "Check [schedule] cron expression validity",
    "Assign a trust tier from the signature",
    "Write the agent to the daemon's agent index in state `registered`",
];

pub fn missing_reference_is_fatal() -> bool {
    false
}

pub static CLI_COMMANDS: &[&str] = &[
    "resolute agent status <name>",
    "resolute agent access show <name>",
    "resolute agent access grant <name> --<scope> <value>",
    "resolute agent access revoke <name> --<scope> <value>",
    "resolute agent budget override <name> --amount <usd>",
];

#[cfg(test)]
mod tests {
    #[test]
    fn a_chat_limit_that_cannot_be_read_holds_every_call_and_starts_nothing() {
        let root = crate::storage::scratch::root().join(format!("chat-limit-unread-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        std::fs::write(layout.config(), "[platforms]\nchat_daily_cost_limit = 1.0\n").unwrap();
        let readable = (super::hold_a_call(&layout, crate::daemon::platforms::THE_OWN_AGENT, "test/model", || false), super::the_chat_over_its_limit(&layout, None));
        std::fs::write(layout.config(), "[platforms\nchat_daily_cost_limit = \n").unwrap();
        let broken = (super::hold_a_call(&layout, crate::daemon::platforms::THE_OWN_AGENT, "test/model", || false), super::the_chat_over_its_limit(&layout, None));
        let _ = std::fs::remove_dir_all(&root);
        assert!(matches!(readable, (super::Holding::Held(_), super::Spending::Within)), "the control failed: a readable cap under its limit was not let through");
        assert!(matches!(&broken.0, super::Holding::Over(why) if why.contains("does not load")), "a chat call went ahead with its cap unreadable");
        assert!(matches!(&broken.1, super::Spending::Unreadable(why) if why.contains("does not load")), "a chat turn was admitted with its cap unreadable");
    }

    #[test]
    fn a_second_session_waits_for_a_call_in_flight_that_would_spend_what_is_left_and_then_stops() {
        let root = crate::storage::scratch::root().join(format!("spend-race-{}", std::process::id()));
        let layout = crate::storage::Layout::at(&root);
        let agent = "racer";
        let dir = crate::agents::identity::install_dir(&layout, agent).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE), format!("[agent]\nname = \"{agent}\"\nversion = \"1.0.0\"\nsummary = \"Racer\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Racer races.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n[budget]\ndaily_cost_limit = 1.0\n")).unwrap();
        let now = crate::events::clock::now_iso8601();
        crate::agents::index::add_model_spend(&layout, agent, "test/model", Some(0.6), false, &now, crate::storage::perms::Policy::default()).unwrap();
        let first = super::hold_a_call(&layout, agent, "test/model", || true);
        assert!(matches!(first, super::Holding::Held(_)), "the control failed: a session within its limit was not let call: {first:?}");
        let (asked, answered) = std::sync::mpsc::channel();
        let racing = std::thread::spawn({
            let layout = layout.clone();
            move || {
                let second = super::hold_a_call(&layout, agent, "test/model", || true);
                asked.send(()).unwrap();
                second
            }
        });
        let let_through_while_held = answered.recv_timeout(std::time::Duration::from_millis(750)).is_ok();
        crate::agents::index::add_model_spend(&layout, agent, "test/model", Some(0.6), false, &crate::events::clock::now_iso8601(), crate::storage::perms::Policy::default()).unwrap();
        drop(first);
        let second = racing.join().unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(!let_through_while_held, "a second session was let call while a call in flight could spend all its agent had left, so both spend past the limit: {second:?}");
        assert!(matches!(&second, super::Holding::Over(why) if why.contains("Budget limit")), "the second session was let call after the first call spent past the limit: {second:?}");
    }

    #[test]
    fn a_second_session_waits_for_an_agents_first_call_whose_cost_nobody_knows_yet() {
        let root = crate::storage::scratch::root().join(format!("spend-first-race-{}", std::process::id()));
        let layout = crate::storage::Layout::at(&root);
        let agent = "first-racer";
        let dir = crate::agents::identity::install_dir(&layout, agent).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE), format!("[agent]\nname = \"{agent}\"\nversion = \"1.0.0\"\nsummary = \"Racer\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Racer races.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n[budget]\ndaily_cost_limit = 1.0\n")).unwrap();
        let first = super::hold_a_call(&layout, agent, "test/model", || true);
        assert!(matches!(first, super::Holding::Held(_)), "the control failed: an agent's first call was not let through: {first:?}");
        let (asked, answered) = std::sync::mpsc::channel();
        let racing = std::thread::spawn({
            let layout = layout.clone();
            move || {
                let second = super::hold_a_call(&layout, agent, "test/model", || true);
                asked.send(()).unwrap();
                second
            }
        });
        let let_through_while_held = answered.recv_timeout(std::time::Duration::from_millis(750)).is_ok();
        crate::agents::index::add_model_spend(&layout, agent, "test/model", Some(0.2), false, &crate::events::clock::now_iso8601(), crate::storage::perms::Policy::default()).unwrap();
        drop(first);
        let second = racing.join().unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(!let_through_while_held, "a second session was let call while the agent's first call, whose cost nobody knows yet, was in flight: {second:?}");
        assert!(matches!(second, super::Holding::Held(_)), "the second session was not let call once the first call's cost was known and left room: {second:?}");
    }

    #[test]
    fn a_turn_does_not_wait_on_its_own_call_hold() {
        let root = crate::storage::scratch::root().join(format!("spend-own-hold-{}", std::process::id()));
        let layout = crate::storage::Layout::at(&root);
        let agent = "self-waiter";
        let dir = crate::agents::identity::install_dir(&layout, agent).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE), format!("[agent]\nname = \"{agent}\"\nversion = \"1.0.0\"\nsummary = \"Waiter\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Waiter waits.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n[budget]\ndaily_cost_limit = 1.0\n")).unwrap();
        let turn = super::hold_a_call(&layout, agent, "test/model", || true);
        assert!(matches!(turn, super::Holding::Held(_)), "the control failed: the turn's own call was not let through: {turn:?}");
        let gave_up_at = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let compaction = super::hold_a_call(&layout, agent, "test/model", || std::time::Instant::now() < gave_up_at);
        drop(turn);
        let _ = std::fs::remove_dir_all(&root);
        assert!(matches!(compaction, super::Holding::Held(_)), "a turn waited on the call hold it holds itself, so a compaction it asks for mid-turn never starts: {compaction:?}");
    }

    #[test]
    fn the_operator_alarm_and_the_agent_sentence_are_different_messages() {
        let agent_sentence = super::budget_message(super::Period::Daily);
        assert_eq!(
            agent_sentence,
            "Budget limit reached (daily). All sessions are paused; the operator can lift the limit.",
            "the agent's fixed wording changed"
        );

        let alarm = super::budget_alarm(super::Period::Daily, "scout");
        assert_ne!(alarm, agent_sentence, "the two audiences got one message");

        assert!(alarm.contains("scout"), "{alarm}");
        assert!(alarm.contains("daily"), "{alarm}");

        assert!(
            alarm.contains("resolute agent budget override scout"),
            "the alarm must name the command that lifts it: {alarm}"
        );
        assert!(
            !agent_sentence.contains("resolute"),
            "the agent's fixed sentence must not grow a command: {agent_sentence}"
        );
    }

    use super::*;

    fn scout() -> Compartment {
        Compartment::new(
            "scout",
            Access {
                projects: vec!["/home/user/projects/acme-store".into()],
                can_message: vec!["coo".into()],
                can_read_memory: vec![MemoryGrant::Project(
                    "/home/user/projects/acme-store".into(),
                )],
                ..Access::default()
            },
        )
    }

    #[test]
    fn a_spend_that_cannot_be_read_is_neither_within_a_limit_nor_one_that_was_reached() {
        let at = crate::storage::scratch::root().join(format!(
            "resolute-accessbudget-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&at);
        let layout = crate::storage::Layout::at(at.clone());
        std::fs::create_dir_all(layout.agents()).unwrap();
        std::fs::write(layout.agents().join("index.jsonl"), "{not an agent row\n").unwrap();

        let agent = crate::agents::identity::load(
            "scout",
            "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\n\
             persona = \"scout validates every source before surfacing a claim.\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n\n\
             [budget]\ndaily_cost_limit = 1\n",
        )
        .expect("the fixture manifest parses");
        assert!(agent.budget.declared(), "the fixture declares no budget");

        let said = super::over_limit(&layout, &agent, None);
        let super::Spending::Unreadable(why) = &said else {
            panic!("a spend nobody could read was answered as {said:?}");
        };
        assert!(
            why.contains("cannot be read"),
            "the refusal does not say the spend could not be read: {why}"
        );
        assert_eq!(
            said.recorded_cause().as_str(),
            "error",
            "a session stopped by an unreadable index records a cause nobody observed"
        );
        assert_eq!(
            said.stops_the_session(),
            Some(why.as_str()),
            "a spend nobody could read let the session carry on"
        );
        let alarm = super::over_limit_alarm(&layout, &agent, None);
        assert!(
            matches!(alarm, super::Spending::Unreadable(_)),
            "the operator alarm was silent about a spend nobody could read: {alarm:?}"
        );

        let _ = std::fs::remove_dir_all(&at);
    }

    fn bare() -> Compartment {
        Compartment::new("scout", Access::default())
    }

    #[test]
    fn an_agent_reaches_only_its_assigned_projects() {
        let scout = scout();
        let actor = Actor::agent("scout");
        assert!(
            scout
                .may_access_project(&actor, "/home/user/projects/acme-store")
                .is_ok()
        );
        let err = scout
            .may_access_project(&actor, "/home/user/projects/marketing-campaigns")
            .unwrap_err();
        assert!(err.to_string().contains("default to deny"), "{err}");
    }

    #[test]
    fn an_agent_with_no_declared_projects_reaches_none() {
        assert!(
            bare()
                .may_access_project(&Actor::agent("scout"), "anything")
                .is_err()
        );
    }

    #[test]
    fn a_second_project_of_the_same_folder_name_is_not_the_assigned_one() {
        let scout = scout();
        let actor = Actor::agent("scout");
        assert!(
            scout
                .may_access_project(&actor, "/srv/someone-else/acme-store")
                .is_err(),
            "a different project of the same folder name was reachable"
        );
        assert!(
            scout
                .may_read_memory(
                    &actor,
                    &MemoryTarget::Project("/srv/someone-else/acme-store".into())
                )
                .is_err(),
            "its memory was readable, which is the same hole through the other door"
        );
        assert!(
            scout
                .may_access_project(&actor, "/home/user/projects/acme-store")
                .is_ok()
        );
    }

    #[test]
    fn a_neighbor_that_starts_the_same_is_not_a_prefix_match() {
        let scout = scout();
        let actor = Actor::agent("scout");
        for near in [
            "/home/user/projects/acme-store-archive",
            "/home/user/projects/acme-store/subdir",
            "/home/user/projects",
        ] {
            assert!(
                scout.may_access_project(&actor, near).is_err(),
                "{near} matched an assigned project it only resembles"
            );
        }
    }

    #[test]
    fn the_same_path_written_two_ways_is_the_same_project() {
        let scout = scout();
        let actor = Actor::agent("scout");
        for spelling in [
            "/home/user/projects/acme-store/",
            "/home/user//projects/acme-store",
            "/home/user/projects/./acme-store",
            "/home/user/projects/marketing-campaigns/../acme-store",
        ] {
            assert!(
                scout.may_access_project(&actor, spelling).is_ok(),
                "{spelling} is the assigned project written differently"
            );
        }
    }

    #[test]
    fn an_entry_that_is_not_a_full_path_is_refused_rather_than_kept() {
        for relative in [
            "acme-store",
            "projects/acme-store",
            "./store",
            "",
        ] {
            let err = check_project_entry(relative).unwrap_err();
            assert!(err.contains("full path"), "{err}");
        }
        assert!(check_project_entry("/home/user/projects/acme-store").is_ok());
    }

    #[test]
    fn normalizing_leaves_a_path_that_is_already_plain_alone() {
        assert_eq!(
            normalize_project("/home/user/projects/store"),
            "/home/user/projects/store"
        );
        assert_eq!(normalize_project("/"), "/");
        assert_eq!(normalize_project("/../srv"), "/srv");
    }

    #[test]
    fn an_agent_reads_its_own_memory() {
        assert!(
            bare()
                .may_read_memory(&Actor::agent("scout"), &MemoryTarget::Agent("scout".into()))
                .is_ok()
        );
    }

    #[test]
    fn one_agent_does_not_read_another_agents_memory() {
        let err = scout()
            .may_read_memory(
                &Actor::agent("scout"),
                &MemoryTarget::Agent("analyst".into()),
            )
            .unwrap_err();
        assert!(err.to_string().contains("isolation"), "{err}");
    }

    #[test]
    fn a_teammate_is_not_thereby_readable() {
        assert!(
            scout()
                .may_read_memory(
                    &Actor::agent("scout"),
                    &MemoryTarget::Agent("writer".into())
                )
                .is_err()
        );
    }

    #[test]
    fn an_explicit_agent_grant_opens_one_partition_and_no_more() {
        let granted = Compartment::new(
            "scout",
            Access {
                can_read_memory: vec![MemoryGrant::Agent("analyst".into())],
                ..Access::default()
            },
        );
        let actor = Actor::agent("scout");
        assert!(
            granted
                .may_read_memory(&actor, &MemoryTarget::Agent("analyst".into()))
                .is_ok()
        );
        assert!(
            granted
                .may_read_memory(&actor, &MemoryTarget::Agent("auditor".into()))
                .is_err()
        );
    }

    #[test]
    fn an_assigned_project_carries_its_memory() {
        assert!(
            scout()
                .may_read_memory(
                    &Actor::agent("scout"),
                    &MemoryTarget::Project("/home/user/projects/acme-store".into())
                )
                .is_ok()
        );
    }

    #[test]
    fn an_unassigned_projects_memory_stays_shut() {
        let err = scout()
            .may_read_memory(
                &Actor::agent("scout"),
                &MemoryTarget::Project("/home/user/projects/marketing-campaigns".into()),
            )
            .unwrap_err();
        assert!(
            err.to_string().contains("neither an assigned project"),
            "{err}"
        );
    }

    #[test]
    fn a_grant_names_its_kind() {
        assert_eq!(
            MemoryGrant::parse("project:/home/user/projects/acme-store"),
            Some(MemoryGrant::Project(
                "/home/user/projects/acme-store".into()
            ))
        );
        assert_eq!(
            MemoryGrant::parse("agent:analyst"),
            Some(MemoryGrant::Agent("analyst".into()))
        );
    }

    #[test]
    fn an_unprefixed_grant_is_refused_rather_than_guessed() {
        assert_eq!(MemoryGrant::parse("analyst"), None);
        assert_eq!(MemoryGrant::parse("team:research"), None);
        assert_eq!(MemoryGrant::parse("agent:"), None);
    }

    #[test]
    fn a_grant_round_trips() {
        for raw in [
            "project:/home/user/projects/acme-store",
            "agent:analyst",
        ] {
            assert_eq!(MemoryGrant::parse(raw).unwrap().to_entry(), raw);
        }
    }

    #[test]
    fn the_operator_is_governed_by_none_of_this() {
        let locked = bare();
        let operator = Actor::Operator;
        assert!(locked.may_access_project(&operator, "anything").is_ok());
        assert!(
            locked
                .may_read_memory(&operator, &MemoryTarget::Agent("analyst".into()))
                .is_ok()
        );
    }

    #[test]
    fn an_agent_cannot_claim_the_operators_name() {
        assert!(Actor::agent(OPERATOR).is_operator());
        assert!(!Actor::agent("scout").is_operator());
    }

    #[test]
    fn a_tool_restriction_only_ever_narrows() {
        let runtime = super::super::identity::Runtime {
            allowed_tools: Some(vec!["read".into(), "grep".into()]),
            disallowed_tools: vec!["bash".into()],
            ..super::super::identity::Runtime::default()
        };
        assert!(runtime.permits_tool("read"));
        assert!(!runtime.permits_tool("bash"));
        assert!(!runtime.permits_tool("write"));
        assert!(runtime.permits_tool("Read"));
        assert!(!runtime.permits_tool("Bash"));
        assert!(TOOL_RESTRICTION_IS_A_FLOOR.contains("never widens"));
    }

    #[test]
    fn a_budget_breach_pauses_the_sessions_and_not_the_agent() {
        assert_eq!(
            budget_pause_state(),
            crate::session::state::State::WaitingUserInput
        );
    }

    #[test]
    fn the_project_refusal_is_the_declared_sentence() {
        assert_eq!(
            project_refusal("scout", "marketing-campaigns"),
            "Agent scout not authorized for project marketing-campaigns."
        );
    }

    #[test]
    fn the_access_check_comes_before_the_permission_pipeline() {
        assert_eq!(PIPELINE_ORDER.len(), 5);
        assert!(PIPELINE_ORDER[0].contains("Agent access check"));
        assert!(PIPELINE_ORDER.last().unwrap().contains("Grant prompt"));
    }

    #[test]
    fn a_granted_partition_is_reachable_but_not_preloaded() {
        let granted = Compartment::new(
            "scout",
            Access {
                projects: vec!["/home/user/projects/acme-store".into()],
                can_read_memory: vec![MemoryGrant::Agent("analyst".into())],
                ..Access::default()
            },
        );
        let target = MemoryTarget::Agent("analyst".into());
        assert!(
            granted
                .may_read_memory(&Actor::agent("scout"), &target)
                .is_ok()
        );
        assert!(!preloaded(&granted, &target));
    }

    #[test]
    fn the_preload_carries_the_agents_own_memory_and_its_projects() {
        let scout = scout();
        assert!(preloaded(&scout, &MemoryTarget::Agent("scout".into())));
        assert!(preloaded(
            &scout,
            &MemoryTarget::Project("/home/user/projects/acme-store".into())
        ));
        assert!(!preloaded(
            &scout,
            &MemoryTarget::Project("/home/user/projects/marketing-campaigns".into())
        ));
    }

    #[test]
    fn an_operator_grant_widens_the_manifest_without_editing_it() {
        let overlay = Overlay {
            granted_projects: vec!["/home/user/projects/marketing-campaigns".into()],
            ..Overlay::default()
        };
        let effective = overlay.apply(&scout().access);
        assert!(
            effective
                .projects
                .contains(&"/home/user/projects/marketing-campaigns".to_string())
        );
        assert!(
            effective
                .projects
                .contains(&"/home/user/projects/acme-store".to_string())
        );
    }

    #[test]
    fn an_operator_revocation_takes_away_a_manifest_scope() {
        let overlay = Overlay {
            revoked_projects: vec!["/home/user/projects/acme-store".into()],
            ..Overlay::default()
        };
        assert!(overlay.apply(&scout().access).projects.is_empty());
    }

    #[test]
    fn granting_and_revoking_the_same_name_lands_on_the_tighter_reading() {
        let overlay = Overlay {
            granted_projects: vec!["/home/user/projects/marketing-campaigns".into()],
            revoked_projects: vec!["/home/user/projects/marketing-campaigns".into()],
            ..Overlay::default()
        };
        assert!(
            !overlay
                .apply(&scout().access)
                .projects
                .contains(&"/home/user/projects/marketing-campaigns".to_string())
        );
    }

    #[test]
    fn an_empty_overlay_changes_nothing() {
        assert_eq!(Overlay::default().apply(&scout().access), scout().access);
    }

    #[test]
    fn the_check_runs_before_the_turn_that_would_break_the_limit() {
        let verdict = budget_check(Some(5.00), Some(4.90), Some(0.20), Period::Daily);
        let BudgetVerdict::PauseAllSessions { message, .. } = verdict else {
            panic!("4.90 + 0.20 is over 5.00");
        };
        assert_eq!(
            message,
            "Budget limit reached (daily). All sessions are paused; the operator can lift the limit."
        );
    }

    #[test]
    fn the_budget_message_is_broken_where_an_eighty_column_block_can_show_it() {
        let one_line = budget_message(Period::Daily);
        let broken = budget_message_lines(&one_line);

        assert_eq!(broken.replace('\n', " "), one_line);

        let widest = broken
            .lines()
            .enumerate()
            .map(|(i, l)| l.chars().count() + if i == 0 { "Error: ".len() } else { 0 })
            .max()
            .unwrap_or(0);
        assert!(
            widest <= 80 - 4,
            "a line still overflows an 80-column error block: {broken}"
        );

        assert!(one_line.chars().count() + "Error: ".len() > 80 - 4);
    }

    #[test]
    fn a_turn_that_lands_exactly_on_the_limit_runs() {
        assert_eq!(
            budget_check(Some(5.00), Some(4.80), Some(0.20), Period::Daily),
            BudgetVerdict::Proceed
        );
    }

    #[test]
    fn an_unknown_projected_cost_does_not_stop_the_agent_working() {
        assert_eq!(
            budget_check(Some(5.00), Some(4.90), None, Period::Daily),
            BudgetVerdict::Proceed
        );
        assert_eq!(
            budget_check(None, Some(4.90), Some(9.00), Period::Daily),
            BudgetVerdict::Proceed
        );
    }

    #[test]
    fn an_override_raises_the_limit_for_this_period_only() {
        assert_eq!(effective_limit(Some(50.0), Some(10.0)), Some(60.0));
        assert_eq!(effective_limit(Some(50.0), None), Some(50.0));
        assert_eq!(effective_limit(None, Some(10.0)), None);
        assert!(!override_survives_period_reset());
    }

    #[test]
    fn the_two_billing_periods_name_themselves() {
        assert_eq!(Period::Daily.as_str(), "daily");
        assert_eq!(Period::Monthly.as_str(), "monthly");
    }

    #[test]
    fn install_validates_seven_things_and_lands_on_registered() {
        assert_eq!(INSTALL_STEPS.len(), 7);
        assert!(INSTALL_STEPS.last().unwrap().contains("registered"));
        assert!(INSTALL_STEPS[3].contains("token is not checked"));
    }

    #[test]
    fn a_reference_to_something_not_installed_yet_is_a_warning() {
        assert!(!missing_reference_is_fatal());
        assert_eq!(CLI_COMMANDS.len(), 5);
    }

    #[test]
    fn what_this_session_has_already_spent_counts_against_the_limit() {
        let at = crate::storage::scratch::root().join(format!(
            "resolute-budget-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).unwrap();
        let layout = crate::storage::Layout::at(&at);

        let dir = super::super::identity::install_dir(&layout, "scout").expect("an agent directory");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(super::super::identity::MANIFEST_FILE),
            "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
             summary = \"Researcher\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\npersona = \"Scout checks sources.\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n\n\
             [budget]\ndaily_cost_limit = 1.00\n",
        )
        .unwrap();
        let body =
            std::fs::read_to_string(dir.join(super::super::identity::MANIFEST_FILE)).unwrap();
        let agent = super::super::identity::load("scout", &body).unwrap();
        assert!(
            agent.budget.declared(),
            "the manifest must declare a budget"
        );

        assert_eq!(
            over_limit(&layout, &agent, None),
            Spending::Within,
            "a fresh agent inside its budget was stopped"
        );
        assert_eq!(
            over_limit(&layout, &agent, Some(0.25)),
            Spending::Within,
            "a quarter of a dollar against a dollar limit was stopped"
        );

        assert_eq!(
            over_limit(&layout, &agent, Some(1.50)),
            Spending::Over(budget_message(Period::Daily)),
            "a session that spent past its agent's daily limit kept going"
        );

        let _ = std::fs::remove_dir_all(&at);
    }
}

#[cfg(test)]
mod project_spelling_tests {
    use super::*;

    fn overlay(granted: &[&str], revoked: &[&str]) -> Overlay {
        Overlay {
            granted_projects: granted.iter().map(|s| s.to_string()).collect(),
            revoked_projects: revoked.iter().map(|s| s.to_string()).collect(),
            granted_can_message: Vec::new(),
            revoked_can_message: Vec::new(),
            home_devices: None,
            shared_memory: None,
        }
    }

    fn declaring(projects: &[&str]) -> Access {
        Access {
            projects: projects.iter().map(|s| s.to_string()).collect(),
            can_message: Vec::new(),
            can_read_memory: Vec::new(),
            ..Access::default()
        }
    }

    #[test]
    fn a_revoke_removes_the_project_it_names_however_either_is_spelled() {
        for (declared, revoked) in [
            ("/srv/work/beta", "/srv/work/beta/"),
            ("/srv/work/beta/", "/srv/work/beta"),
            ("/srv/work/beta", "/srv/work/./beta"),
            ("/srv/work/beta", "/srv/work//beta"),
        ] {
            let left = overlay(&[], &[revoked]).apply(&declaring(&[declared]));
            assert!(
                left.projects.is_empty(),
                "revoking `{revoked}` against `{declared}` left {:?}, so the \
                 command reported a removal it did not make",
                left.projects
            );
        }
    }

    #[test]
    fn a_revoke_removes_a_grant_however_either_is_spelled() {
        let left = overlay(&["/srv/work/beta/"], &["/srv/work/beta"]).apply(&declaring(&[]));
        assert!(
            left.projects.is_empty(),
            "a granted project was not removed by the revoke that names it: {:?}",
            left.projects
        );
    }

    #[test]
    fn a_grant_of_a_project_already_reachable_adds_nothing() {
        let left = overlay(&["/srv/work/beta/"], &[]).apply(&declaring(&["/srv/work/beta"]));
        assert_eq!(
            left.projects.len(),
            1,
            "the same project is listed twice under two spellings: {:?}",
            left.projects
        );
    }

    #[test]
    fn a_revoke_removes_only_the_project_it_names() {
        let left = overlay(&[], &["/srv/work/beta"])
            .apply(&declaring(&["/srv/work/beta", "/srv/work/beta-two"]));
        assert_eq!(
            left.projects,
            vec!["/srv/work/beta-two".to_string()],
            "a revoke reached a project whose path merely starts the same way"
        );
    }

    #[test]
    fn a_peer_is_compared_by_the_one_spelling_a_name_has() {
        let held = Overlay {
            granted_projects: Vec::new(),
            revoked_projects: Vec::new(),
            granted_can_message: vec!["atlas".to_string()],
            revoked_can_message: vec!["atlas/".to_string()],
            home_devices: None,
            shared_memory: None,
        };
        let left = held.apply(&declaring(&[]));
        assert_eq!(
            left.can_message,
            vec!["atlas".to_string()],
            "a peer was removed by a spelling that is not its name"
        );
    }
}

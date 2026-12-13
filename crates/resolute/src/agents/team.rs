pub const MANIFEST_FILE: &str = "team.toml";

pub const TASK_ASSIGNED_EVENT: &str = "task_assigned";
pub const TASK_COMPLETED_EVENT: &str = "task_completed";

pub const OPERATOR: &str = "operator";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub agent: String,
    pub role: String,
    pub reports_to: Option<String>,
}

impl Member {
    pub fn peer(agent: &str, role: &str) -> Member {
        Member {
            agent: agent.to_string(),
            role: role.to_string(),
            reports_to: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Team {
    pub name: String,
    pub summary: String,
    pub members: Vec<Member>,
}

impl Team {
    pub fn contains(&self, agent: &str) -> bool {
        self.members.iter().any(|m| m.agent == agent)
    }

    pub fn member(&self, agent: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.agent == agent)
    }

    pub fn is_flat(&self) -> bool {
        self.members.iter().all(|m| m.reports_to.is_none())
    }

    pub fn reports(&self, agent: &str) -> Vec<&Member> {
        self.members
            .iter()
            .filter(|m| m.reports_to.as_deref() == Some(agent))
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskAssignment {
    pub task_id: String,
    pub assigner: String,
    pub assignee: String,
    pub description: String,
    pub priority: i64,
    pub deadline: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskCompletion {
    pub task_id: String,
    pub agent: String,
    pub success: bool,
    pub result: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DelegationRefused {
    NotAMember {
        agent: String,
        team: String,
    },
    CrossTeamDisallowed {
        assigner: String,
        assignee: String,
    },
    CrossTeamNotMessageable {
        assigner: String,
        assignee: String,
    },
    AtTaskLimit {
        agent: String,
        active: u32,
        max: u32,
    },
}

impl std::fmt::Display for DelegationRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DelegationRefused::NotAMember { agent, team } => write!(
                f,
                "Agent `{agent}` is not a member of team `{team}` and cannot delegate within it."
            ),
            DelegationRefused::CrossTeamDisallowed { assigner, assignee } => write!(
                f,
                "Agent `{assigner}` cannot delegate to `{assignee}`: they are not on the same team \
                 and allow_cross_team_delegation is false."
            ),
            DelegationRefused::CrossTeamNotMessageable { assigner, assignee } => write!(
                f,
                "Agent `{assigner}` cannot delegate to `{assignee}`: cross-team delegation is \
                 allowed but `{assignee}` is not in its can_message list."
            ),
            DelegationRefused::AtTaskLimit { agent, active, max } => write!(
                f,
                "Agent `{agent}` already has {active} active tasks and the team's \
                 max_active_tasks_per_agent is {max}. It will not accept another."
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskPolicy {
    pub max_active_tasks_per_agent: u32,
    pub task_timeout_sec: u64,
    pub allow_cross_team_delegation: bool,
}

impl Default for TaskPolicy {
    fn default() -> TaskPolicy {
        TaskPolicy {
            max_active_tasks_per_agent: 5,
            task_timeout_sec: 3600,
            allow_cross_team_delegation: false,
        }
    }
}

pub fn may_delegate(
    team: &Team,
    policy: &TaskPolicy,
    assigner: &str,
    assignee: &str,
    assignee_active_tasks: u32,
    assigner_can_message: &[String],
) -> Result<(), DelegationRefused> {
    if assigner == OPERATOR {
        return Ok(());
    }
    if !team.contains(assigner) {
        return Err(DelegationRefused::NotAMember {
            agent: assigner.to_string(),
            team: team.name.clone(),
        });
    }
    if !team.contains(assignee) {
        if !policy.allow_cross_team_delegation {
            return Err(DelegationRefused::CrossTeamDisallowed {
                assigner: assigner.to_string(),
                assignee: assignee.to_string(),
            });
        }
        if !assigner_can_message.iter().any(|a| a == assignee) {
            return Err(DelegationRefused::CrossTeamNotMessageable {
                assigner: assigner.to_string(),
                assignee: assignee.to_string(),
            });
        }
    }
    if assignee_active_tasks >= policy.max_active_tasks_per_agent {
        return Err(DelegationRefused::AtTaskLimit {
            agent: assignee.to_string(),
            active: assignee_active_tasks,
            max: policy.max_active_tasks_per_agent,
        });
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    Assigned,
    Completed,
    Failed,
    Expired,
}

impl TaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskState::Assigned => "assigned",
            TaskState::Completed => "completed",
            TaskState::Failed => "failed",
            TaskState::Expired => "expired",
        }
    }
}

pub fn task_state(completion: Option<&TaskCompletion>, deadline_passed: bool) -> TaskState {
    match completion {
        Some(c) if c.success => TaskState::Completed,
        Some(_) => TaskState::Failed,
        None if deadline_passed => TaskState::Expired,
        None => TaskState::Assigned,
    }
}

pub fn cancellation(task_id: &str, agent: &str) -> TaskCompletion {
    TaskCompletion {
        task_id: task_id.to_string(),
        agent: agent.to_string(),
        success: false,
        result: "canceled by operator".into(),
    }
}

pub const EXPIRY_DOES_NOT_KILL: &str = "The daemon marks a task expired but does not kill the session. The agent may \
     still be working, so the operator decides what happens next.";

pub const NO_TEAM_EVENTS: &str = "Events are per-session: task_assigned, task_completed, agent_message. Team state is derived \
     from member agent states and task events; team.toml is the source of truth for structure.";

pub static CLI_COMMANDS: &[&str] = &[
    "resolute team list",
    "resolute team show <name>",
    "resolute team tasks <name>",
    "resolute team tasks <name> --active",
    "resolute team tasks <name> --completed",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TeamError {
    Syntax {
        dir: String,
        detail: String,
    },
    MissingField {
        dir: String,
        field: String,
    },
    BadName {
        dir: String,
        name: String,
        why: &'static str,
    },
    NoMembers {
        dir: String,
    },
    ReportingCycle {
        dir: String,
        chain: Vec<String>,
    },
    UnknownSuperior {
        dir: String,
        member: String,
        superior: String,
    },
    BadValue {
        dir: String,
        field: String,
        found: String,
        allowed: &'static str,
    },
}

const REQUIRED_IN_A_TEAM: &[&str] = &["name", "summary"];

const REQUIRED_IN_A_MEMBER: &[&str] = &["agent", "role"];

impl std::fmt::Display for TeamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TeamError::Syntax { dir, detail } => write!(
                f,
                "Team `{dir}` manifest is not valid TOML: {detail}. Team not loaded."
            ),
            TeamError::MissingField { dir, field } => {
                let needs = match field.strip_prefix("member.") {
                    Some(_) => format!("Every member entry needs {}.", REQUIRED_IN_A_MEMBER.join(", ")),
                    None => format!("The team table needs {}.", REQUIRED_IN_A_TEAM.join(", ")),
                };
                write!(
                    f,
                    "Team `{dir}` manifest missing required field `{field}`. {needs} Team not loaded."
                )
            }
            TeamError::BadName { dir, name, why } => write!(
                f,
                "Team `{dir}` has invalid name `{name}`: {why}. A name is lowercase \
                 letters, digits and hyphens."
            ),
            TeamError::NoMembers { dir } => write!(
                f,
                "Team `{dir}` declares no members. A team with nobody in it cannot be assigned \
                 anything."
            ),
            TeamError::ReportingCycle { dir, chain } => write!(
                f,
                "Team `{dir}` has a circular reporting line: {}. No chain can terminate, so the \
                 org chart cannot be drawn.",
                chain.join(" -> ")
            ),
            TeamError::UnknownSuperior {
                dir,
                member,
                superior,
            } => write!(
                f,
                "Team `{dir}` member `{member}` reports to `{superior}`, who is neither a member \
                 of the team nor the operator."
            ),
            TeamError::BadValue {
                dir,
                field,
                found,
                allowed,
            } => write!(
                f,
                "Team `{dir}` manifest field `{field}` is `{found}`, and it must be {allowed}. \
                 Team not loaded."
            ),
        }
    }
}

pub const DEFAULT_LICENSE: &str = "AGPL-3.0";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamPackage {
    pub team: Team,
    pub license: String,
    pub policy: TaskPolicy,
}

#[derive(Clone, Debug, Default)]
pub struct Installed {
    pub teams: Vec<(String, TeamPackage)>,
    pub unread: Vec<(String, String)>,
}

impl Installed {
    pub fn team_named(&self, name: &str) -> Option<&TeamPackage> {
        self.teams
            .iter()
            .find(|(dir, _)| dir == name)
            .map(|(_, package)| package)
    }

    pub fn unread_team_named(&self, name: &str) -> Option<&str> {
        self.unread
            .iter()
            .find(|(dir, _)| dir == name)
            .map(|(_, why)| why.as_str())
    }

    pub fn teams_holding(&self, agent: &str) -> Vec<&TeamPackage> {
        self.teams
            .iter()
            .map(|(_, package)| package)
            .filter(|package| package.team.contains(agent))
            .collect()
    }

    pub fn caveat(&self) -> Option<String> {
        if self.unread.is_empty() {
            return None;
        }
        Some(format!(
            "{} could not be read, so who is on {} is not known and is not counted here: {}",
            match self.unread.len() {
                1 => "One team".to_string(),
                n => format!("{n} teams"),
            },
            match self.unread.len() {
                1 => "it",
                _ => "them",
            },
            self.unread
                .iter()
                .map(|(_, why)| why.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        ))
    }
}

pub fn teams_on_disk(layout: &crate::storage::Layout) -> Installed {
    let mut found = Installed::default();
    let root = layout.teams();
    let listing = match std::fs::read_dir(&root) {
        Ok(listing) => listing,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return found,
        Err(err) => {
            found.unread.push((
                String::new(),
                format!("{} cannot be listed: {err}.", root.display()),
            ));
            return found;
        }
    };
    for item in listing {
        let item = match item {
            Ok(item) => item,
            Err(err) => {
                found.unread.push((
                    String::new(),
                    format!("an entry of {} cannot be read: {err}.", root.display()),
                ));
                continue;
            }
        };
        let dir = item.path();
        let name = item.file_name().to_string_lossy().to_string();
        match std::fs::metadata(&dir) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => continue,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                found
                    .unread
                    .push((name, format!("what {} is cannot be told: {err}.", dir.display())));
                continue;
            }
        }
        let file = dir.join(MANIFEST_FILE);
        let body = match crate::storage::atomic::read_regular_text(&file) {
            Ok(body) => body,
            Err(err) => {
                found
                    .unread
                    .push((name, format!("{} cannot be read: {err}.", file.display())));
                continue;
            }
        };
        match load(&name, &body) {
            Ok(package) => found.teams.push((name, package)),
            Err(err) => found
                .unread
                .push((name, format!("{} does not load: {err}", file.display()))),
        }
    }
    found.teams.sort_by(|a, b| a.0.cmp(&b.0));
    found.unread.sort();
    found
}

pub fn reporting_cycle(team: &Team) -> Option<Vec<String>> {
    for start in &team.members {
        let mut seen = vec![start.agent.clone()];
        let mut current = start.reports_to.clone();
        while let Some(superior) = current {
            if superior == OPERATOR {
                break;
            }
            if seen.contains(&superior) {
                seen.push(superior);
                return Some(seen);
            }
            seen.push(superior.clone());
            current = team.member(&superior).and_then(|m| m.reports_to.clone());
        }
    }
    None
}

pub fn load(dir: &str, text: &str) -> Result<TeamPackage, TeamError> {
    use toml_edit::{Document, Item};

    let doc = Document::parse(text).map_err(|err| TeamError::Syntax {
        dir: dir.to_string(),
        detail: err.to_string().lines().next().unwrap_or("").to_string(),
    })?;

    let bad_value = |field: String, found: &dyn std::fmt::Display, allowed: &'static str| TeamError::BadValue {
        dir: dir.to_string(),
        field,
        found: found.to_string().trim().to_string(),
        allowed,
    };
    let str_at = |table: &str, key: &str| -> Result<Option<String>, TeamError> {
        match doc.get(table).and_then(|held| held.get(key)) {
            None => Ok(None),
            Some(item) => item
                .as_str()
                .map(|text| Some(text.to_string()))
                .ok_or_else(|| bad_value(format!("{table}.{key}"), item, "text in quotes")),
        }
    };
    let required = |table: &str, key: &str| -> Result<String, TeamError> {
        str_at(table, key)?.ok_or_else(|| TeamError::MissingField {
            dir: dir.to_string(),
            field: format!("{table}.{key}"),
        })
    };

    let name = required("team", "name")?;
    crate::agents::identity::check_name(&name).map_err(|why| TeamError::BadName {
        dir: dir.to_string(),
        name: name.clone(),
        why,
    })?;
    let summary = required("team", "summary")?;

    let mut members = Vec::new();
    if let Some(entries) = doc.get("member").and_then(Item::as_array_of_tables) {
        for entry in entries {
            let field = |key: &str| -> Result<String, TeamError> {
                entry
                    .get(key)
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .ok_or_else(|| TeamError::MissingField {
                        dir: dir.to_string(),
                        field: format!("member.{key}"),
                    })
            };
            members.push(Member {
                agent: field("agent")?,
                role: field("role")?,
                reports_to: match entry.get("reports_to") {
                    None => None,
                    Some(item) => Some(
                        item.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| bad_value("member.reports_to".to_string(), item, "text in quotes"))?,
                    ),
                },
            });
        }
    }
    if members.is_empty() {
        return Err(TeamError::NoMembers {
            dir: dir.to_string(),
        });
    }

    let team = Team {
        name,
        summary,
        members,
    };

    for member in &team.members {
        if let Some(superior) = &member.reports_to
            && superior != OPERATOR
            && !team.contains(superior)
        {
            return Err(TeamError::UnknownSuperior {
                dir: dir.to_string(),
                member: member.agent.clone(),
                superior: superior.clone(),
            });
        }
    }
    if let Some(chain) = reporting_cycle(&team) {
        return Err(TeamError::ReportingCycle {
            dir: dir.to_string(),
            chain,
        });
    }

    let default = TaskPolicy::default();
    let policy_item = |key: &str| doc.get("task_policy").and_then(|held| held.get(key));
    let at_least_one = |key: &str| -> Result<Option<i64>, TeamError> {
        match policy_item(key) {
            None => Ok(None),
            Some(item) => match item.as_integer() {
                Some(n) if n >= 1 && n <= i64::from(u32::MAX) => Ok(Some(n)),
                _ => Err(bad_value(format!("task_policy.{key}"), item, "a whole number from 1 to 4294967295")),
            },
        }
    };
    let policy = TaskPolicy {
        max_active_tasks_per_agent: at_least_one("max_active_tasks_per_agent")?
            .map(|n| n as u32)
            .unwrap_or(default.max_active_tasks_per_agent),
        task_timeout_sec: at_least_one("task_timeout_sec")?
            .map(|n| n as u64)
            .unwrap_or(default.task_timeout_sec),
        allow_cross_team_delegation: match policy_item("allow_cross_team_delegation") {
            None => default.allow_cross_team_delegation,
            Some(item) => item.as_bool().ok_or_else(|| {
                bad_value("task_policy.allow_cross_team_delegation".to_string(), item, "true or false")
            })?,
        },
    };

    Ok(TeamPackage {
        team,
        license: str_at("team", "license")?.unwrap_or_else(|| DEFAULT_LICENSE.to_string()),
        policy,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn team_package_records_refuse_a_pipe() {
        crate::storage::atomic::regular_file_tests::check_outcome(RESEARCH.as_bytes(), |fixture, fifo| {
            let home = fixture.parent().unwrap().join("team-home");
            let layout = crate::storage::Layout::at(&home);
            let target = layout.teams().join("research-team").join(super::MANIFEST_FILE);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::rename(fixture, &target).unwrap();
            let found = super::teams_on_disk(&layout);
            assert_eq!(found.teams.len(), usize::from(!fifo));
            assert_eq!(found.unread.len(), usize::from(fifo));
            if fifo {
                let why = &found.unread[0].1;
                assert!(why.contains("not a regular file") && why.contains(&target.display().to_string()), "{why}");
            }
            std::fs::rename(&target, fixture).unwrap();
            std::fs::remove_dir_all(home).unwrap();
        });
    }

    use super::*;

    fn research_team() -> Team {
        Team {
            name: "research-team".into(),
            summary: "Research and writing team".into(),
            members: vec![
                Member::peer("scout", "researcher"),
                Member::peer("writer", "writer"),
            ],
        }
    }

    fn with_a_coo() -> Team {
        let mut team = research_team();
        team.members.push(Member {
            agent: "coo".into(),
            role: "orchestrator".into(),
            reports_to: Some(OPERATOR.into()),
        });
        team.members[0].reports_to = Some("coo".into());
        team
    }

    #[test]
    fn a_team_directory_that_cannot_be_looked_at_is_named() {
        use std::os::unix::fs::PermissionsExt;
        let at = crate::storage::scratch::root().join(format!(
            "resolute-team-unstat-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&at);
        let layout = crate::storage::Layout::at(at.join("home"));
        let hidden = at.join("hidden");
        std::fs::create_dir_all(hidden.join("inner")).unwrap();
        std::fs::create_dir_all(layout.teams()).unwrap();
        std::os::unix::fs::symlink(hidden.join("inner"), layout.teams().join("linked")).unwrap();
        let control = teams_on_disk(&layout);
        assert!(control.unread.iter().any(|(name, _)| name == "linked"), "the control failed: an empty team directory has no manifest to read");
        std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::metadata(hidden.join("inner")).is_ok();
        let found = teams_on_disk(&layout);
        std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o700)).unwrap();
        let _ = std::fs::remove_dir_all(&at);
        if readable_anyway {
            crate::enforcement::stood_down(
                "a team directory this account may not look at",
                Some("this account looked inside a mode-000 directory, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert!(
            found.unread.iter().any(|(name, why)| name == "linked" && why.contains("cannot be told")),
            "a team directory that could not be looked at was passed over: {:?}",
            found.unread
        );
    }

    #[test]
    fn a_two_agent_team_needs_no_hierarchy() {
        let team = research_team();
        assert!(team.is_flat());
        assert!(team.contains("scout"));
        assert_eq!(team.member("writer").unwrap().role, "writer");
    }

    #[test]
    fn a_single_agent_is_a_team() {
        let solo = Team {
            name: "solo".into(),
            summary: "One worker".into(),
            members: vec![Member::peer("scout", "researcher")],
        };
        assert!(solo.is_flat());
        assert!(solo.contains("scout"));
    }

    #[test]
    fn a_hierarchy_is_expressible_when_the_operator_wants_one() {
        let team = with_a_coo();
        assert!(!team.is_flat());
        assert_eq!(team.reports("coo").len(), 1);
        assert_eq!(
            team.member("coo").unwrap().reports_to.as_deref(),
            Some(OPERATOR)
        );
    }

    fn delegate(team: &Team, assigner: &str, assignee: &str) -> Result<(), DelegationRefused> {
        may_delegate(team, &TaskPolicy::default(), assigner, assignee, 0, &[])
    }

    #[test]
    fn a_peer_can_delegate_to_a_peer() {
        assert!(delegate(&research_team(), "scout", "writer").is_ok());
    }

    #[test]
    fn reports_to_does_not_gate_delegation() {
        let team = with_a_coo();
        assert!(delegate(&team, "scout", "coo").is_ok());
        assert!(delegate(&team, "coo", "scout").is_ok());
    }

    #[test]
    fn cross_team_delegation_is_off_by_default() {
        assert!(matches!(
            delegate(&research_team(), "scout", "auditor"),
            Err(DelegationRefused::CrossTeamDisallowed { .. })
        ));
    }

    #[test]
    fn an_outsider_cannot_delegate_inside_the_team() {
        assert_eq!(
            delegate(&research_team(), "auditor", "scout"),
            Err(DelegationRefused::NotAMember {
                agent: "auditor".into(),
                team: "research-team".into(),
            })
        );
    }

    #[test]
    fn allowing_cross_team_still_requires_can_message() {
        let policy = TaskPolicy {
            allow_cross_team_delegation: true,
            ..TaskPolicy::default()
        };
        let team = research_team();
        assert!(matches!(
            may_delegate(&team, &policy, "scout", "auditor", 0, &[]),
            Err(DelegationRefused::CrossTeamNotMessageable { .. })
        ));
        assert!(
            may_delegate(
                &team,
                &policy,
                "scout",
                "auditor",
                0,
                &["auditor".to_string()]
            )
            .is_ok()
        );
    }

    #[test]
    fn an_agent_at_its_task_limit_takes_no_more() {
        let team = research_team();
        let policy = TaskPolicy::default();
        assert!(may_delegate(&team, &policy, "scout", "writer", 4, &[]).is_ok());
        assert_eq!(
            may_delegate(&team, &policy, "scout", "writer", 5, &[]),
            Err(DelegationRefused::AtTaskLimit {
                agent: "writer".into(),
                active: 5,
                max: 5,
            })
        );
    }

    #[test]
    fn the_operator_delegates_to_anyone_past_every_restriction() {
        let team = research_team();
        let policy = TaskPolicy::default();
        assert!(may_delegate(&team, &policy, OPERATOR, "scout", 99, &[]).is_ok());
        assert!(may_delegate(&team, &policy, OPERATOR, "auditor", 99, &[]).is_ok());
    }

    #[test]
    fn a_refusal_says_which_boundary_was_crossed() {
        let err = delegate(&research_team(), "scout", "auditor").unwrap_err();
        assert!(err.to_string().contains("auditor"), "{err}");
        assert!(
            err.to_string().contains("allow_cross_team_delegation"),
            "{err}"
        );
    }

    #[test]
    fn the_task_policy_defaults_are_the_conservative_ones() {
        let default = TaskPolicy::default();
        assert_eq!(default.max_active_tasks_per_agent, 5);
        assert_eq!(default.task_timeout_sec, 3600);
        assert!(!default.allow_cross_team_delegation);
    }

    fn completion(success: bool) -> TaskCompletion {
        TaskCompletion {
            task_id: "t_001".into(),
            agent: "scout".into(),
            success,
            result: "done".into(),
        }
    }

    #[test]
    fn a_task_with_no_completion_event_is_still_assigned() {
        assert_eq!(task_state(None, false), TaskState::Assigned);
    }

    #[test]
    fn success_and_failure_come_from_the_same_event() {
        assert_eq!(
            task_state(Some(&completion(true)), false),
            TaskState::Completed
        );
        assert_eq!(
            task_state(Some(&completion(false)), false),
            TaskState::Failed
        );
    }

    #[test]
    fn a_completed_task_does_not_expire_afterwards() {
        assert_eq!(
            task_state(Some(&completion(true)), true),
            TaskState::Completed
        );
        assert_eq!(task_state(None, true), TaskState::Expired);
    }

    #[test]
    fn expiry_marks_but_does_not_kill() {
        assert!(EXPIRY_DOES_NOT_KILL.contains("does not kill"));
    }

    #[test]
    fn a_cancellation_is_a_failed_completion_naming_the_operator() {
        let canceled = cancellation("t_001", "scout");
        assert!(!canceled.success);
        assert_eq!(canceled.result, "canceled by operator");
        assert_eq!(task_state(Some(&canceled), false), TaskState::Failed);
    }

    #[test]
    fn the_four_task_states_name_themselves() {
        for (state, name) in [
            (TaskState::Assigned, "assigned"),
            (TaskState::Completed, "completed"),
            (TaskState::Failed, "failed"),
            (TaskState::Expired, "expired"),
        ] {
            assert_eq!(state.as_str(), name);
        }
    }

    #[test]
    fn a_task_policy_written_in_the_wrong_shape_is_refused_rather_than_defaulted() {
        assert!(load("research-team", RESEARCH).is_ok(), "the control failed: the fixture does not load");
        for (from, to, field) in [
            ("max_active_tasks_per_agent = 5", "max_active_tasks_per_agent = \"2\"", "task_policy.max_active_tasks_per_agent"),
            ("max_active_tasks_per_agent = 5", "max_active_tasks_per_agent = -1", "task_policy.max_active_tasks_per_agent"),
            ("task_timeout_sec = 3600", "task_timeout_sec = 0", "task_policy.task_timeout_sec"),
            ("task_timeout_sec = 3600", "task_timeout_sec = \"600\"", "task_policy.task_timeout_sec"),
        ] {
            assert_eq!(RESEARCH.matches(from).count(), 1, "the fixture no longer carries `{from}`");
            match load("research-team", &RESEARCH.replace(from, to)) {
                Err(TeamError::BadValue { field: named, .. }) => assert_eq!(named, field, "{to}"),
                other => panic!("`{to}` was not refused by name: {other:?}"),
            }
        }
    }

    const RESEARCH: &str = r#"
[team]
name = "research-team"
summary = "Research and writing"

[[member]]
agent = "scout"
role = "researcher"

[[member]]
agent = "writer"
role = "writer"

[[member]]
agent = "coo"
role = "orchestrator"
reports_to = "operator"

[task_policy]
max_active_tasks_per_agent = 5
task_timeout_sec = 3600
allow_cross_team_delegation = false
"#;

    #[test]
    fn the_declared_team_file_parses() {
        let package = load("research-team", RESEARCH).unwrap();
        assert_eq!(package.team.name, "research-team");
        assert_eq!(package.team.members.len(), 3);
        assert_eq!(
            package.team.member("coo").unwrap().reports_to.as_deref(),
            Some(OPERATOR)
        );
        assert_eq!(package.policy, TaskPolicy::default());
    }

    #[test]
    fn the_license_defaults_to_agpl() {
        assert_eq!(load("research-team", RESEARCH).unwrap().license, "AGPL-3.0");
        let text = RESEARCH.replace(
            "summary = \"Research and writing\"",
            "summary = \"Research and writing\"\nlicense = \"MIT\"",
        );
        assert_eq!(load("research-team", &text).unwrap().license, "MIT");
    }

    #[test]
    fn an_absent_task_policy_takes_the_defaults() {
        let text = RESEARCH.split("[task_policy]").next().unwrap();
        assert_eq!(
            load("research-team", text).unwrap().policy,
            TaskPolicy::default()
        );
    }

    #[test]
    fn a_team_needs_a_name_a_summary_and_a_member() {
        for missing in ["name =", "summary ="] {
            let text: String = RESEARCH
                .lines()
                .filter(|l| !l.starts_with(missing))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(matches!(
                load("research-team", &text),
                Err(TeamError::MissingField { .. })
            ));
        }
        let empty = "[team]\nname = \"research-team\"\nsummary = \"Nobody\"\n";
        assert_eq!(
            load("research-team", empty),
            Err(TeamError::NoMembers {
                dir: "research-team".into()
            })
        );
    }

    #[test]
    fn a_missing_team_field_names_every_field_its_table_needs_and_the_lists_are_the_parsers() {
        assert!(load("research-team", RESEARCH).is_ok(), "the control failed: the fixture does not load");
        for (table, fields) in [("team", REQUIRED_IN_A_TEAM), ("member", REQUIRED_IN_A_MEMBER)] {
            for field in fields {
                let section = RESEARCH.find(&if table == "team" { "[team]".to_string() } else { "[[member]]".to_string() }).unwrap();
                let line = RESEARCH[section..].lines().find(|line| line.starts_with(&format!("{field} = "))).unwrap();
                let without = format!("{}{}", &RESEARCH[..section], RESEARCH[section..].replacen(&format!("{line}\n"), "", 1));
                let said = load("research-team", &without).err().map(|err| err.to_string()).unwrap_or_default();
                assert!(said.contains(&format!("`{table}.{field}`")), "`{table}.{field}` is listed as required and a manifest without it was not refused for it: {said}");
                assert!(fields.iter().all(|needed| said.contains(needed)), "the refusal for `{table}.{field}` does not name every field its table needs: {said}");
            }
        }
    }

    #[test]
    fn a_member_needs_both_an_agent_and_a_role() {
        let text = RESEARCH.replace("role = \"researcher\"", "");
        assert_eq!(
            load("research-team", &text),
            Err(TeamError::MissingField {
                dir: "research-team".into(),
                field: "member.role".into(),
            })
        );
    }

    #[test]
    fn a_circular_reporting_line_is_rejected_at_load() {
        let text = RESEARCH
            .replace(
                "agent = \"scout\"\nrole = \"researcher\"",
                "agent = \"scout\"\nrole = \"researcher\"\nreports_to = \"writer\"",
            )
            .replace(
                "agent = \"writer\"\nrole = \"writer\"",
                "agent = \"writer\"\nrole = \"writer\"\nreports_to = \"scout\"",
            );
        let err = load("research-team", &text).unwrap_err();
        assert!(matches!(err, TeamError::ReportingCycle { .. }));
        assert!(err.to_string().contains("scout"), "{err}");
    }

    #[test]
    fn an_agent_reporting_to_itself_is_a_cycle() {
        let text = RESEARCH.replace(
            "agent = \"scout\"\nrole = \"researcher\"",
            "agent = \"scout\"\nrole = \"researcher\"\nreports_to = \"scout\"",
        );
        assert!(matches!(
            load("research-team", &text),
            Err(TeamError::ReportingCycle { .. })
        ));
    }

    #[test]
    fn reporting_to_the_operator_terminates_the_chain() {
        assert_eq!(reporting_cycle(&with_a_coo()), None);
    }

    #[test]
    fn a_superior_who_is_not_on_the_team_is_refused() {
        let text = RESEARCH.replace("reports_to = \"operator\"", "reports_to = \"ceo\"");
        assert_eq!(
            load("research-team", &text),
            Err(TeamError::UnknownSuperior {
                dir: "research-team".into(),
                member: "coo".into(),
                superior: "ceo".into(),
            })
        );
    }

    #[test]
    fn a_team_name_outside_the_character_class_is_refused() {
        let text = RESEARCH.replace("name = \"research-team\"", "name = \"Research Team\"");
        assert!(matches!(
            load("research-team", &text),
            Err(TeamError::BadName { .. })
        ));
    }

    #[test]
    fn broken_toml_is_reported_not_panicked_on() {
        assert!(matches!(
            load("research-team", "[team\nname ="),
            Err(TeamError::Syntax { .. })
        ));
    }

    #[test]
    fn teams_are_structural_and_emit_no_events_of_their_own() {
        assert!(NO_TEAM_EVENTS.contains("derived"));
        assert_eq!(CLI_COMMANDS.len(), 5);

        let team_events: Vec<&str> = crate::events::schema::EVENT_TYPES
            .iter()
            .map(|schema| schema.name)
            .filter(|name| name.starts_with("team"))
            .collect();
        assert!(
            team_events.is_empty(),
            "team-level events are declared, so this claim is wrong: {team_events:?}"
        );
        for named in ["task_assigned", "task_completed", "agent_message"] {
            assert!(
                crate::events::schema::EVENT_TYPES
                    .iter()
                    .any(|schema| schema.name == named),
                "`{named}` is named by this claim and the event catalog does not declare it"
            );
        }
    }

    #[test]
    fn a_task_carries_what_the_rule_lists() {
        let task = TaskAssignment {
            task_id: "t_001".into(),
            assigner: "coo".into(),
            assignee: "scout".into(),
            description: "survey the retrieval literature".into(),
            priority: 2,
            deadline: Some(crate::events::clock::iso8601(1_000_000_000)),
        };
        assert_eq!(task.assignee, "scout");
        assert_eq!(task.priority, 2);
        assert!(task.deadline.is_some());
    }

    #[test]
    fn a_task_without_a_deadline_is_still_a_task() {
        let task = TaskAssignment {
            task_id: "t_002".into(),
            assigner: OPERATOR.into(),
            assignee: "writer".into(),
            description: "draft the summary".into(),
            priority: 0,
            deadline: None,
        };
        assert_eq!(task.deadline, None);
    }

    #[test]
    fn completion_records_failure_as_plainly_as_success() {
        let failed = TaskCompletion {
            task_id: "t_001".into(),
            agent: "scout".into(),
            success: false,
            result: "source paywalled, no clean citation".into(),
        };
        assert!(!failed.success);
        assert!(!failed.result.is_empty());
    }

    #[test]
    fn the_event_names_are_the_declared_ones() {
        assert_eq!(TASK_ASSIGNED_EVENT, "task_assigned");
        assert_eq!(TASK_COMPLETED_EVENT, "task_completed");
    }
}

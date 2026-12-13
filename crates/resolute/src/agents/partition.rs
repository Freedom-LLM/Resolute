use super::access::{Actor, Compartment, Denied, MemoryTarget};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Partition {
    OwnAgent,
    Project,
    Shared,
    OtherAgent(String),
}

impl Partition {
    pub fn parse(raw: &str) -> Option<Partition> {
        Some(match raw {
            "agent" => Partition::OwnAgent,
            "project" => Partition::Project,
            "shared" => Partition::Shared,
            other => match other.split_once(':') {
                Some(("agent", name)) if !name.is_empty() => {
                    Partition::OtherAgent(name.to_string())
                }
                _ => return None,
            },
        })
    }

    pub fn tag(&self) -> String {
        match self {
            Partition::OwnAgent => "agent".into(),
            Partition::Project => "project".into(),
            Partition::Shared => "shared".into(),
            Partition::OtherAgent(name) => format!("agent:{name}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Search,
    Read,
    Write,
    Remove,
    List,
}

impl Operation {
    pub fn as_str(self) -> &'static str {
        match self {
            Operation::Search => "search",
            Operation::Read => "read",
            Operation::Write => "write",
            Operation::Remove => "remove",
            Operation::List => "list",
        }
    }

    pub fn mutates(self) -> bool {
        matches!(self, Operation::Write | Operation::Remove)
    }
}

pub fn authorize(
    compartment: &Compartment,
    actor: &Actor,
    operation: Operation,
    partition: &Partition,
    project: Option<&str>,
) -> Result<(), Denied> {
    match partition {
        Partition::OwnAgent => Ok(()),

        Partition::OtherAgent(name) if *name == compartment.agent => Ok(()),
        Partition::OtherAgent(name) => {
            if operation.mutates() {
                return Err(Denied {
                    agent: compartment.agent.clone(),
                    reason: format!(
                        "cannot {} agent `{name}` memory. Cross-agent access is read-only, grant \
                         or no grant.",
                        operation.as_str()
                    ),
                });
            }
            compartment.may_read_memory(actor, &MemoryTarget::Agent(name.clone()))
        }

        Partition::Shared if operation.mutates() && *actor != Actor::Operator => Err(Denied {
            agent: compartment.agent.clone(),
            reason: "cannot write the memory every session shares: it is the operator's. Write your own \
                     agent memory instead."
                .into(),
        }),
        Partition::Shared if actor.is_operator() || compartment.agent == super::team::OPERATOR || compartment.access.shared_memory => Ok(()),
        Partition::Shared => Err(Denied {
            agent: compartment.agent.clone(),
            reason: format!(
                "cannot read the memory every session shares: it holds the operator's own `user` and `feedback` memories, \
                 which only the operator's own assistant reads until the operator turns it on for this agent with \
                 `resolute agent access grant {} --shared-memory`.",
                compartment.agent
            ),
        }),

        Partition::Project => {
            let Some(project) = project else {
                return Err(Denied {
                    agent: compartment.agent.clone(),
                    reason: "the session is not working on a project, so there is no project \
                             memory to reach."
                        .into(),
                });
            };
            if operation.mutates() {
                return compartment.may_access_project(actor, project);
            }
            compartment.may_read_memory(actor, &MemoryTarget::Project(project.to_string()))
        }
    }
}

pub fn visible_partitions(project: Option<&str>) -> Vec<Partition> {
    let mut out = vec![Partition::OwnAgent, Partition::Shared];
    if project.is_some() {
        out.push(Partition::Project);
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preload {
    pub persona: String,
    pub agent_index: String,
    pub project_index: Option<String>,
    pub wake_reason: Option<String>,
}

impl Preload {
    pub fn render(&self) -> String {
        let mut out = String::new();
        if !self.persona.is_empty() {
            out.push_str(&self.persona);
            out.push_str("\n\n");
        }
        if let Some(reason) = &self.wake_reason {
            out.push_str(reason);
            out.push_str("\n\n");
        }
        out.push_str(&self.agent_index);
        if let Some(project) = &self.project_index {
            out.push_str("\n\n");
            out.push_str(project);
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Migration {
    NotNeeded,
    RunScript(String),
    WarnIncompatible { warning: String },
}

pub static MIGRATION_SCRIPTS: &[&str] = &["migrate.sh", "migrate.py"];

fn major(version: &str) -> Option<u64> {
    version.split('.').next()?.parse().ok()
}

pub fn migration(from_version: &str, to_version: &str, package_files: &[String]) -> Migration {
    if let (Some(from), Some(to)) = (major(from_version), major(to_version))
        && from == to
    {
        return Migration::NotNeeded;
    }
    for script in MIGRATION_SCRIPTS {
        if package_files.iter().any(|f| f == script) {
            return Migration::RunScript((*script).to_string());
        }
    }
    Migration::WarnIncompatible {
        warning: format!(
            "Agent memory format may be incompatible across the {from_version} -> {to_version} \
             major version change and the package ships no migration script. Memory is preserved \
             but may not load correctly. Clear it with `resolute agent memory clear <name>` or migrate it \
             by hand."
        ),
    }
}

pub const NO_IN_SESSION_SYNC: &str = "A running session's [memory] preload is frozen for its duration, with one \
     enumerated exception: the cache table invalidates the memory slot on a mode swap. Concurrent \
     sessions otherwise see each other's writes on their next wake, and a same-topic collision \
     resolves as last write wins; the atomic write keeps the file whole either way.";

#[cfg(test)]
mod tests {
    use super::super::access::{Access, MemoryGrant};
    use super::*;

    fn scout() -> Compartment {
        Compartment::new(
            "scout",
            Access {
                projects: vec!["acme-store".into()],
                can_read_memory: vec![MemoryGrant::Agent("analyst".into())],
                ..Access::default()
            },
        )
    }

    fn actor() -> Actor {
        Actor::agent("scout")
    }

    #[test]
    fn the_partition_argument_takes_its_four_forms() {
        assert_eq!(Partition::parse("agent"), Some(Partition::OwnAgent));
        assert_eq!(Partition::parse("project"), Some(Partition::Project));
        assert_eq!(Partition::parse("shared"), Some(Partition::Shared));
        assert_eq!(
            Partition::parse("agent:analyst"),
            Some(Partition::OtherAgent("analyst".into()))
        );
    }

    #[test]
    fn an_unrecognized_partition_is_refused_rather_than_defaulted() {
        for bad in ["team", "agent:", "project:foo", ""] {
            assert_eq!(Partition::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn results_carry_their_partition_tag() {
        assert_eq!(Partition::OwnAgent.tag(), "agent");
        assert_eq!(Partition::Project.tag(), "project");
        assert_eq!(
            Partition::OtherAgent("analyst".into()).tag(),
            "agent:analyst"
        );
    }

    #[test]
    fn an_agent_does_what_it_likes_in_its_own_partition() {
        for op in [
            Operation::Search,
            Operation::Read,
            Operation::Write,
            Operation::Remove,
            Operation::List,
        ] {
            assert!(
                authorize(&scout(), &actor(), op, &Partition::OwnAgent, None).is_ok(),
                "{op:?}"
            );
        }
    }

    #[test]
    fn a_granted_peer_partition_is_readable() {
        assert!(
            authorize(
                &scout(),
                &actor(),
                Operation::Read,
                &Partition::OtherAgent("analyst".into()),
                None
            )
            .is_ok()
        );
    }

    #[test]
    fn a_granted_peer_partition_is_never_writable() {
        for op in [Operation::Write, Operation::Remove] {
            let err = authorize(
                &scout(),
                &actor(),
                op,
                &Partition::OtherAgent("analyst".into()),
                None,
            )
            .unwrap_err();
            assert!(err.to_string().contains("read-only"), "{err}");
        }
    }

    #[test]
    fn an_ungranted_peer_partition_is_not_even_readable() {
        assert!(
            authorize(
                &scout(),
                &actor(),
                Operation::Read,
                &Partition::OtherAgent("auditor".into()),
                None
            )
            .is_err()
        );
    }

    #[test]
    fn an_agent_may_write_its_assigned_projects_memory() {
        assert!(
            authorize(
                &scout(),
                &actor(),
                Operation::Write,
                &Partition::Project,
                Some("acme-store")
            )
            .is_ok()
        );
    }

    #[test]
    fn an_agent_cannot_touch_an_unassigned_projects_memory() {
        for op in [Operation::Read, Operation::Write] {
            assert!(
                authorize(
                    &scout(),
                    &actor(),
                    op,
                    &Partition::Project,
                    Some("marketing-campaigns")
                )
                .is_err(),
                "{op:?}"
            );
        }
    }

    #[test]
    fn a_projectless_session_has_no_project_memory_to_reach() {
        let err = authorize(
            &scout(),
            &actor(),
            Operation::Read,
            &Partition::Project,
            None,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("not working on a project"),
            "{err}"
        );
    }

    #[test]
    fn naming_your_own_partition_the_long_way_still_works() {
        assert!(
            authorize(
                &scout(),
                &actor(),
                Operation::Write,
                &Partition::OtherAgent("scout".into()),
                None
            )
            .is_ok()
        );
    }

    #[test]
    fn only_the_operators_own_assistant_reads_the_shared_memory_unless_the_operator_turns_it_on_and_only_the_operator_writes_it() {
        let scout = Compartment::new("scout", Access::default());
        let granted = Compartment::new("scout", Access { shared_memory: true, ..Access::default() });
        let operator = Compartment::new(crate::agents::team::OPERATOR, Access::default());
        for operation in [Operation::Read, Operation::Search, Operation::List] {
            let denied = authorize(&scout, &actor(), operation, &Partition::Shared, None).expect_err("an installed agent read the operator's shared memory without being given it");
            assert!(denied.reason.contains("resolute agent access grant scout --shared-memory"), "the refusal does not say how the operator turns it on: {}", denied.reason);
            assert!(authorize(&granted, &actor(), operation, &Partition::Shared, None).is_ok(), "an agent the operator gave the shared memory cannot {}", operation.as_str());
            assert!(authorize(&operator, &Actor::Operator, operation, &Partition::Shared, None).is_ok(), "the operator's own assistant cannot {} the shared memory", operation.as_str());
        }
        let refused = authorize(&granted, &actor(), Operation::Write, &Partition::Shared, None).expect_err("an agent wrote the operator's shared memory");
        assert!(refused.reason.contains("own agent memory"), "{}", refused.reason);
        assert!(authorize(&operator, &Actor::Operator, Operation::Write, &Partition::Shared, None).is_ok(), "the operator cannot write the shared memory");
    }

    #[test]
    fn search_covers_the_visible_partitions_and_no_granted_ones() {
        assert_eq!(visible_partitions(None), vec![Partition::OwnAgent, Partition::Shared]);
        assert_eq!(
            visible_partitions(Some("acme-store")),
            vec![Partition::OwnAgent, Partition::Shared, Partition::Project]
        );
    }

    #[test]
    fn the_preload_is_assembled_in_the_declared_order() {
        let preload = Preload {
            persona: "Scout is meticulous.".into(),
            agent_index: "# Agent memory".into(),
            project_index: Some("# Project memory".into()),
            wake_reason: None,
        };
        let rendered = preload.render();
        let persona = rendered.find("Scout is meticulous").unwrap();
        let agent = rendered.find("# Agent memory").unwrap();
        let project = rendered.find("# Project memory").unwrap();
        assert!(persona < agent && agent < project);
    }

    #[test]
    fn a_projectless_agent_still_gets_persona_and_its_own_memory() {
        let preload = Preload {
            persona: "Scout is meticulous.".into(),
            agent_index: "# Agent memory".into(),
            project_index: None,
            wake_reason: None,
        };
        let rendered = preload.render();
        assert!(rendered.contains("Scout is meticulous"));
        assert!(rendered.contains("# Agent memory"));
    }

    #[test]
    fn a_minor_update_needs_no_migration() {
        assert_eq!(migration("1.0.0", "1.3.2", &[]), Migration::NotNeeded);
    }

    #[test]
    fn a_major_update_runs_the_packages_script_if_it_ships_one() {
        assert_eq!(
            migration("1.0.0", "2.0.0", &["migrate.sh".to_string()]),
            Migration::RunScript("migrate.sh".into())
        );
        assert_eq!(
            migration("1.0.0", "2.0.0", &["migrate.py".to_string()]),
            Migration::RunScript("migrate.py".into())
        );
    }

    #[test]
    fn a_major_update_without_a_script_warns_and_keeps_the_memory() {
        let Migration::WarnIncompatible { warning } = migration("1.0.0", "2.0.0", &[]) else {
            panic!("should warn");
        };
        assert!(warning.contains("preserved"), "{warning}");
    }

    #[test]
    fn an_unreadable_version_is_treated_as_a_major_change() {
        assert!(matches!(
            migration("nightly", "2.0.0", &[]),
            Migration::WarnIncompatible { .. }
        ));
    }

    #[test]
    fn concurrent_sessions_see_each_other_on_their_next_wake() {
        assert!(NO_IN_SESSION_SYNC.contains("next wake"));
        assert!(NO_IN_SESSION_SYNC.contains("last write wins"));
    }
}

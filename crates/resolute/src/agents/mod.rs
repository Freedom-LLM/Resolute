pub mod access;
pub mod admission;
pub mod assistant;
pub mod builtin;
pub mod bundle;
pub mod bus;
pub mod chat_words;
pub mod comms;
pub mod connector;
pub mod discord;
pub mod identity;
pub mod index;
pub mod inflight;
pub mod lifecycle;
pub mod notices;
pub mod orchestration;
pub(crate) mod origin;
pub mod partition;
pub mod platform;
pub mod schedule;
pub mod scheduler;
pub mod slack;
pub mod tasks;
pub mod team;
pub mod telegram;
pub mod waiting;
pub mod wake;
pub(crate) mod uninstall;

pub const MEMORY_DEFAULT_IS_PRIVATE: &str = "Each agent's memory partition is private. Cross-agent access is granted explicitly through \
     access control, never inherited from being on the same team.";

pub struct Partitions;

impl Partitions {
    pub(crate) fn key_of(agent: &str) -> String {
        crate::memory::sanitize_project_path(agent)
    }

    pub fn agent_dir(layout: &crate::storage::Layout, agent: &str) -> std::path::PathBuf {
        layout.memory().join(format!(
            "{}{}",
            crate::memory::AGENT_PARTITION_PREFIX,
            Partitions::key_of(agent)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agents_memory_is_keyed_by_agent_and_spans_its_projects() {
        let layout = crate::storage::Layout::at(std::path::Path::new("/tmp/rt"));
        let first = Partitions::agent_dir(&layout, "scout");
        assert!(first.ends_with("memory/agent_scout"), "{}", first.display());
        assert_eq!(first, Partitions::agent_dir(&layout, "scout"));
    }

    #[test]
    fn a_project_cannot_sanitize_onto_an_agents_partition() {
        let layout = crate::storage::Layout::at(std::path::Path::new("/tmp/rt"));
        assert_ne!(
            crate::memory::project_dir(&layout, "/agent_scout"),
            Partitions::agent_dir(&layout, "scout")
        );
    }

    #[test]
    fn two_agents_do_not_share_a_partition() {
        let layout = crate::storage::Layout::at(std::path::Path::new("/tmp/rt"));
        assert_ne!(
            Partitions::agent_dir(&layout, "scout"),
            Partitions::agent_dir(&layout, "analyst")
        );
    }

    #[test]
    fn a_project_partition_is_never_an_agent_partition() {
        let layout = crate::storage::Layout::at(std::path::Path::new("/tmp/rt"));
        let project = crate::memory::project_dir(&layout, "/home/user/proj");
        let agent = Partitions::agent_dir(&layout, "scout");
        assert_ne!(project, agent);
        assert!(!project.to_string_lossy().contains("agent_"));
    }

    #[test]
    fn isolation_is_the_default_and_is_written_down() {
        assert!(MEMORY_DEFAULT_IS_PRIVATE.contains("never inherited"));
    }
}

pub mod history;
pub mod metric;
pub mod project;
pub mod report;
pub mod scoreboard;

pub const PROJECT_SUBDIR: &str = ".resolute";

pub fn project_file(project_root: &std::path::Path) -> std::path::PathBuf {
    project_root
        .join(PROJECT_SUBDIR)
        .join(project::MANIFEST_FILE)
}

pub fn scoreboard_file(project_root: &std::path::Path) -> std::path::PathBuf {
    project_root
        .join(PROJECT_SUBDIR)
        .join(scoreboard::SCOREBOARD_FILE)
}

pub fn history_file(project_root: &std::path::Path) -> std::path::PathBuf {
    project_root
        .join(PROJECT_SUBDIR)
        .join(history::HISTORY_FILE)
}

pub fn active(project_toml_exists: bool, config_enabled: bool) -> bool {
    project_toml_exists && config_enabled
}

pub const DEFAULT_ENABLED: bool = true;

pub const MODES_CANNOT_TOUCH_REPORTING: &str = "Reporting is orthogonal to modes. There is no mode override field and no mode hook; a mode \
     cannot tighten, loosen, enable or disable the reporting system.";

pub const TASKS_AND_METRICS_ARE_ORTHOGONAL: &str = "Tasks track work; metrics track state. The task_id on a metric_reported event links a report \
     to a task and is informational, not access control.";

pub static MCP_METHODS: &[&str] = &["scoreboard.get", "scoreboard.history"];

pub static CLI_COMMANDS: &[&str] = &[
    "resolute project list",
    "resolute project show [path]",
    "resolute scoreboard [path]",
    "resolute scoreboard <metric> [path]",
    "resolute scoreboard --stale [path]",
    "resolute scoreboard --json [path]",
    "resolute scoreboard --all",
    "resolute scoreboard history <metric> [path]",
    "resolute scoreboard history <metric> --limit <n>",
];

pub const SLASH_COMMAND: &str = "/scoreboard";

pub const MULTI_PROJECT_IS_A_FILE_SCAN: &str = "The daemon tracks known project directories from session metadata and cross-project queries \
     scan them. There is no project registry and no database.";

pub static EXCLUSIONS: &[(&str, &str)] = &[
    (
        "auto-harvested metrics",
        "metrics are authored, not derived from harvested state",
    ),
    (
        "alerting and threshold notifications",
        "the canary tool handles monitoring",
    ),
    (
        "dashboards and web visualization",
        "the dashboard does not draw the scoreboard; `resolute scoreboard`, `/scoreboard` and the MCP resource read it",
    ),
    (
        "database engine",
        "state is kept in JSON and JSONL files rather than a database engine",
    ),
    (
        "LLM-synthesized summaries",
        "no LLM in the data retrieval path; the scoreboard is a mechanical projection",
    ),
    (
        "cross-project aggregation",
        "aggregation requires computation; comparison is the operator reading several boards",
    ),
    (
        "derived metrics and formulas",
        "an agent computes a derived value and reports it as a raw metric",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_files_sit_in_the_project_resolute_directory() {
        let root = std::path::Path::new("/home/user/acme");
        assert!(project_file(root).ends_with(".resolute/project.toml"));
        assert!(scoreboard_file(root).ends_with(".resolute/scoreboard.json"));
        assert!(history_file(root).ends_with(".resolute/metrics.jsonl"));
    }

    #[test]
    fn file_existence_activates_the_system() {
        assert!(active(true, DEFAULT_ENABLED));
        assert!(!active(false, DEFAULT_ENABLED));
    }

    #[test]
    fn the_config_flag_can_only_switch_it_off() {
        assert!(!active(true, false));
        assert!(!active(false, true));
        assert!(active(true, DEFAULT_ENABLED));
    }

    #[test]
    fn the_mcp_surface_is_read_only() {
        assert_eq!(MCP_METHODS, &["scoreboard.get", "scoreboard.history"]);
        assert!(!MCP_METHODS.iter().any(|m| m.ends_with(".update")));
    }

    #[test]
    fn every_declared_method_is_callable_by_some_trust_tier() {
        use crate::mcp::server::{ClientTrust, may_call};
        for method in MCP_METHODS {
            let reachable = [
                ClientTrust::Operator,
                ClientTrust::Monitor,
                ClientTrust::Limited,
            ]
            .into_iter()
            .any(|trust| may_call(trust, method));
            assert!(
                reachable,
                "`{method}` is declared and no trust tier may call it"
            );
        }
        assert!(
            ![
                ClientTrust::Operator,
                ClientTrust::Monitor,
                ClientTrust::Limited,
            ]
            .into_iter()
            .any(|trust| may_call(trust, "scoreboard.incinerate")),
            "an invented method is callable, so the walk above proves nothing"
        );
    }

    #[test]
    fn the_slash_command_shows_the_same_thing_as_the_cli() {
        assert_eq!(SLASH_COMMAND, "/scoreboard");
        assert!(CLI_COMMANDS.contains(&"resolute scoreboard [path]"));
        assert_eq!(CLI_COMMANDS.len(), 9);
    }

    #[test]
    fn the_declared_slash_command_is_one_a_session_parses() {
        let verb = SLASH_COMMAND
            .strip_prefix('/')
            .expect("a slash command starts with a slash");
        assert!(
            crate::cli::known_command(verb),
            "`{SLASH_COMMAND}` is declared and the session does not know it"
        );
        assert!(!crate::cli::known_command("scoreboardz"));
    }

    #[test]
    fn the_seven_exclusions_are_written_down_with_their_reasons() {
        assert_eq!(EXCLUSIONS.len(), 7);
        for (feature, why) in EXCLUSIONS {
            assert!(!feature.is_empty());
            assert!(!why.is_empty(), "{feature}");
        }
        assert!(EXCLUSIONS.iter().any(|(f, _)| f.contains("database")));
        assert!(EXCLUSIONS.iter().any(|(f, _)| f.contains("LLM")));
    }

    #[test]
    fn reporting_is_orthogonal_to_modes_and_to_tasks() {
        assert!(MODES_CANNOT_TOUCH_REPORTING.contains("cannot tighten, loosen"));
        assert!(TASKS_AND_METRICS_ARE_ORTHOGONAL.contains("informational"));
        assert!(MULTI_PROJECT_IS_A_FILE_SCAN.contains("no database"));
    }
}

use toml_edit::Document;

use super::metric::{MetricType, parse_duration};

pub const MANIFEST_FILE: &str = "project.toml";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Role {
    pub agent: String,
    pub role: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metric {
    pub name: String,
    pub reporter: String,
    pub metric_type: MetricType,
    pub summary: String,
    pub stale_after_secs: Option<u64>,
    pub enum_values: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub name: String,
    pub summary: String,
    pub roles: Vec<Role>,
    pub metrics: Vec<Metric>,
}

impl Project {
    pub fn metric(&self, name: &str) -> Option<&Metric> {
        self.metrics.iter().find(|m| m.name == name)
    }

    pub fn referenced_agents(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for name in self
            .roles
            .iter()
            .map(|r| r.agent.as_str())
            .chain(self.metrics.iter().map(|m| m.reporter.as_str()))
        {
            if !out.contains(&name) {
                out.push(name);
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectError {
    Syntax {
        detail: String,
    },
    MissingField {
        field: String,
    },
    BadName {
        name: String,
        why: &'static str,
    },
    BadValue {
        field: String,
        found: String,
        allowed: String,
    },
    DuplicateMetric {
        name: String,
    },
    EnumValuesMissing {
        metric: String,
    },
    EnumValuesForbidden {
        metric: String,
        metric_type: &'static str,
    },
}

const REQUIRED: &[(&str, &[&str])] = &[
    ("project", &["name", "summary"]),
    ("role", &["agent", "role"]),
    ("metric", &["name", "reporter", "summary", "type"]),
];

impl std::fmt::Display for ProjectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProjectError::Syntax { detail } => write!(
                f,
                "project.toml is not valid TOML: {detail}. Reporting system inactive."
            ),
            ProjectError::MissingField { field } => {
                let table = field.split('.').next().unwrap_or_default();
                let needs = match REQUIRED.iter().find(|(held, _)| *held == table) {
                    Some((_, fields)) if field.contains('.') && table == "project" => {
                        format!(" The project table needs {}.", fields.join(", "))
                    }
                    Some((_, fields)) if field.contains('.') => {
                        format!(" Every {table} entry needs {}.", fields.join(", "))
                    }
                    _ => String::new(),
                };
                write!(
                    f,
                    "project.toml missing required field `{field}`.{needs} Reporting system inactive."
                )
            }
            ProjectError::BadName { name, why } => write!(
                f,
                "project.toml has invalid name `{}`: {why}. Reporting system inactive.",
                crate::cli::ui::sanitize::strip_control(name).replace('\n', "?")
            ),
            ProjectError::BadValue {
                field,
                found,
                allowed,
            } => write!(
                f,
                "project.toml field `{field}` has unknown value `{found}`. Allowed: {allowed}."
            ),
            ProjectError::DuplicateMetric { name } => write!(
                f,
                "project.toml declares metric `{name}` more than once. Metric names are unique \
                 within a project; the scoreboard cannot hold two."
            ),
            ProjectError::EnumValuesMissing { metric } => write!(
                f,
                "Metric `{metric}` is type `enum` but declares no enum_values. An enum with no \
                 values accepts nothing."
            ),
            ProjectError::EnumValuesForbidden {
                metric,
                metric_type,
            } => write!(
                f,
                "Metric `{metric}` is type `{metric_type}` but declares enum_values. enum_values \
                 belongs to `enum` alone; leaving it would suggest a constraint that is not \
                 enforced."
            ),
        }
    }
}

pub const NO_METRICS_DECLARED: &str = "Declare one in a [[metric]] entry of the project's .resolute/project.toml. The manual explains this under \"The project definition\".";

pub const NO_PROJECT_SECTION: &str =
    "project.toml exists but has no [project] section. Reporting system inactive.";

pub fn check_project_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("it is empty");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err("only lowercase letters, digits and hyphens are allowed");
    }
    Ok(())
}

pub fn check_metric_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("it is empty");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err("only lowercase letters, digits and underscores are allowed");
    }
    Ok(())
}

fn str_at(doc: &Document<&str>, table: &str, key: &str) -> Option<String> {
    doc.get(table)?.get(key)?.as_str().map(str::to_string)
}

pub fn load(text: &str) -> Result<Project, ProjectError> {
    let doc = Document::parse(text).map_err(|err| ProjectError::Syntax {
        detail: err.to_string().lines().next().unwrap_or("").to_string(),
    })?;

    if doc.get("project").is_none() {
        return Err(ProjectError::MissingField {
            field: "project".into(),
        });
    }

    let required = |table: &str, key: &str| -> Result<String, ProjectError> {
        str_at(&doc, table, key).ok_or_else(|| ProjectError::MissingField {
            field: format!("{table}.{key}"),
        })
    };

    let name = required("project", "name")?;
    check_project_name(&name).map_err(|why| ProjectError::BadName {
        name: name.clone(),
        why,
    })?;
    let summary = required("project", "summary")?;

    let entry_str =
        |entry: &toml_edit::Table, key: &str, what: &str| -> Result<String, ProjectError> {
            entry
                .get(key)
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .ok_or_else(|| ProjectError::MissingField {
                    field: format!("{what}.{key}"),
                })
        };

    let entries_of = |key: &str| -> Result<Option<&toml_edit::ArrayOfTables>, ProjectError> {
        match doc.get(key) {
            None => Ok(None),
            Some(item) => item.as_array_of_tables().map(Some).ok_or_else(|| ProjectError::BadValue {
                field: key.to_string(),
                found: format!("a single `[{key}]` table"),
                allowed: format!("`[[{key}]]` entries, one per {key}"),
            }),
        }
    };

    let mut roles = Vec::new();
    if let Some(entries) = entries_of("role")? {
        for entry in entries {
            roles.push(Role {
                agent: entry_str(entry, "agent", "role")?,
                role: entry_str(entry, "role", "role")?,
            });
        }
    }

    let mut metrics: Vec<Metric> = Vec::new();
    if let Some(entries) = entries_of("metric")? {
        for entry in entries {
            let name = entry_str(entry, "name", "metric")?;
            check_metric_name(&name).map_err(|why| ProjectError::BadName {
                name: name.clone(),
                why,
            })?;
            if metrics.iter().any(|m| m.name == name) {
                return Err(ProjectError::DuplicateMetric { name });
            }
            let reporter = entry_str(entry, "reporter", "metric")?;
            let summary = entry_str(entry, "summary", "metric")?;

            let raw_type = entry_str(entry, "type", "metric")?;
            let metric_type =
                MetricType::parse(&raw_type).ok_or_else(|| ProjectError::BadValue {
                    field: format!("metric.{name}.type"),
                    found: raw_type.clone(),
                    allowed: crate::reporting::metric::METRIC_TYPES.join(", "),
                })?;

            let enum_values: Vec<String> = match entry.get("enum_values") {
                None => Vec::new(),
                Some(item) => item
                    .as_array()
                    .and_then(|a| a.iter().map(|v| v.as_str().map(str::to_string)).collect())
                    .ok_or_else(|| ProjectError::BadValue {
                        field: format!("metric.{name}.enum_values"),
                        found: item.to_string().trim().to_string(),
                        allowed: "a list of text values".to_string(),
                    })?,
            };
            match (metric_type, enum_values.is_empty()) {
                (MetricType::Enum, true) => {
                    return Err(ProjectError::EnumValuesMissing { metric: name });
                }
                (other, false) if other != MetricType::Enum => {
                    return Err(ProjectError::EnumValuesForbidden {
                        metric: name,
                        metric_type: other.as_str(),
                    });
                }
                _ => {}
            }

            let stale_after_secs = match entry.get("stale_after") {
                None => None,
                Some(item) => Some(
                    item.as_str()
                        .and_then(parse_duration)
                        .ok_or_else(|| ProjectError::BadValue {
                            field: format!("metric.{name}.stale_after"),
                            found: item.to_string().trim().to_string(),
                            allowed: "a duration with a unit, e.g. 30m, 24h, 7d".to_string(),
                        })?,
                ),
            };

            metrics.push(Metric {
                name,
                reporter,
                metric_type,
                summary,
                stale_after_secs,
                enum_values,
            });
        }
    }

    Ok(Project {
        name,
        summary,
        roles,
        metrics,
    })
}

pub fn uninstalled_agent_warning(project: &str, agent: &str) -> String {
    format!(
        "Project `{project}` references agent `{agent}`, which is not installed. The metric it \
         reports stays unreported until the agent exists."
    )
}

pub const NOTHING_IS_HARVESTED: &str = "Every metric value arrives through a deliberate Report tool call. The daemon derives nothing \
     from session logs, tool calls or events.";

pub fn read_manifest(root: &std::path::Path) -> std::io::Result<String> {
    let path = super::project_file(root);
    let bytes = crate::tools::beneath::read_beneath_within(root, &path, crate::config::load::CONFIG_FILE_MOST)?;
    String::from_utf8(bytes).map_err(|why| std::io::Error::new(std::io::ErrorKind::InvalidData, why))
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_invalid_project_name_is_said_without_its_control_characters() {
        let said = super::ProjectError::BadName { name: "notes\u{1b}[2J\nproject.toml is valid".into(), why: "it is not a slug" }.to_string();
        assert!(said.contains("notes"), "the control failed: {said}");
        assert!(!said.chars().any(char::is_control), "a repository's project name reached `project list` with its control characters: {said:?}");
    }

    #[test]
    fn a_manifest_refused_for_a_link_says_it_is_a_link_and_claims_no_write() {
        let root = crate::storage::scratch::root().join(format!("manifest-link-said-{}", crate::session::live::new_id()));
        let outside = root.join("outside");
        let project = root.join("project");
        std::fs::create_dir_all(project.join(".resolute")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("project.toml"), "[project]\nname = \"elsewhere\"\n").unwrap();
        std::os::unix::fs::symlink(outside.join("project.toml"), project.join(".resolute/project.toml")).unwrap();
        let leaf = super::read_manifest(&project).unwrap_err().to_string();
        std::fs::remove_dir_all(project.join(".resolute")).unwrap();
        std::os::unix::fs::symlink(&outside, project.join(".resolute")).unwrap();
        let on_the_way = super::read_manifest(&project).unwrap_err().to_string();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(leaf.contains("is a link") && !leaf.contains("os error"), "a manifest that is a link was refused without saying so: {leaf}");
        assert!(on_the_way.contains("has a link on the way to it"), "the control failed: a linked .resolute was not named: {on_the_way}");
        for said in [&leaf, &on_the_way] {
            assert!(!said.contains("nothing was written") && !said.contains("A write follows"), "a refused read was described as a write: {said}");
        }
    }

    #[test]
    fn the_refusal_names_every_metric_type_the_parser_accepts() {
        let err = super::ProjectError::BadValue {
            field: "metric.velocity.type".into(),
            found: "duration".into(),
            allowed: crate::reporting::metric::METRIC_TYPES.join(", "),
        }
        .to_string();
        for ty in crate::reporting::metric::METRIC_TYPES {
            assert!(
                err.contains(ty),
                "the parser accepts `{ty}` and the refusal does not name it: {err}"
            );
            assert!(
                super::MetricType::parse(ty).is_some(),
                "the refusal offers `{ty}` and the parser refuses it: {err}"
            );
        }
        assert!(
            !err.contains("duration,") && !err.contains(", duration"),
            "the refusal offers a type the parser rejects: {err}"
        );
    }

    use super::*;

    #[test]
    fn a_missing_field_names_every_field_its_table_needs_and_the_list_is_the_parsers() {
        let whole = "[project]\nname = \"demo\"\nsummary = \"s\"\n\n[[role]]\nagent = \"keeper\"\nrole = \"Keeper\"\n\n\
                     [[metric]]\nname = \"coverage\"\nreporter = \"keeper\"\nsummary = \"s\"\ntype = \"percent\"\n";
        load(whole).expect("the control failed: a project with exactly the listed fields did not load");
        for (table, fields) in REQUIRED {
            for field in *fields {
                let header = if *table == "project" { "[project]".to_string() } else { format!("[[{table}]]") };
                let section_start = whole.find(&header).unwrap();
                let line = whole[section_start..].lines().find(|line| line.starts_with(&format!("{field} = "))).unwrap();
                let without = format!(
                    "{}{}",
                    &whole[..section_start],
                    whole[section_start..].replacen(&format!("{line}\n"), "", 1)
                );
                let said = load(&without).err().map(|err| err.to_string()).unwrap_or_default();
                assert!(
                    said.contains(&format!("`{table}.{field}`")),
                    "`{table}.{field}` is listed as required and a project without it was not refused for it: {said}"
                );
                assert!(
                    fields.iter().all(|needed| said.contains(needed)),
                    "the refusal for `{table}.{field}` does not name every field the entry needs: {said}"
                );
            }
        }
    }

    const HEAD: &str = "[project]\nname = \"ledger\"\nsummary = \"A ledger\"\n\n";

    fn refused_field(text: &str) -> Option<String> {
        match load(text) {
            Err(ProjectError::BadValue { field, .. }) => Some(field),
            _ => None,
        }
    }

    #[test]
    fn a_metric_written_as_a_single_table_is_refused_rather_than_read_as_none() {
        let listed = format!("{HEAD}[[metric]]\nname = \"lines\"\nreporter = \"keeper\"\ntype = \"number\"\nsummary = \"s\"\n");
        assert_eq!(load(&listed).map(|p| p.metrics.len()), Ok(1), "the control: [[metric]] declares one");
        let single = listed.replace("[[metric]]", "[metric]");
        assert_eq!(refused_field(&single).as_deref(), Some("metric"), "[metric] loaded as a project with no metrics");
        let role = format!("{HEAD}[role]\nagent = \"keeper\"\nrole = \"Keeper\"\n");
        assert_eq!(refused_field(&role).as_deref(), Some("role"), "[role] loaded as a project with no roles");
    }

    #[test]
    fn a_metric_kept_fresh_for_longer_than_the_clock_can_count_is_not_stale_a_minute_later() {
        let declared = format!(
            "{HEAD}[[metric]]\nname = \"lines\"\nreporter = \"keeper\"\ntype = \"number\"\nsummary = \"s\"\nstale_after = \"144115188075855872d\"\n"
        );
        let project = load(&declared).expect("a stale_after this long is a stale_after");
        let window = project.metric("lines").and_then(|metric| metric.stale_after_secs);
        let now = 1_790_000_000;
        assert!(
            !crate::reporting::metric::is_stale(window, Some(now - 60), now),
            "a metric the operator said stays fresh for ever reads stale a minute after it was reported: window {window:?}"
        );
    }

    #[test]
    fn a_metric_field_of_the_wrong_kind_is_refused_rather_than_dropped() {
        let metric = |extra: &str, kind: &str| {
            format!("{HEAD}[[metric]]\nname = \"lines\"\nreporter = \"keeper\"\ntype = \"{kind}\"\nsummary = \"s\"\n{extra}")
        };
        assert_eq!(
            refused_field(&metric("stale_after = 3600\n", "number")).as_deref(),
            Some("metric.lines.stale_after"),
            "a stale_after written as a number read as never stale"
        );
        assert_eq!(
            refused_field(&metric("enum_values = [\"open\", 1]\n", "enum")).as_deref(),
            Some("metric.lines.enum_values"),
            "an enum value that is not text was dropped"
        );
        assert!(
            load(&metric("stale_after = \"24h\"\nenum_values = [\"open\", \"shut\"]\n", "enum")).is_ok(),
            "the control: text values load"
        );
    }

    const PROJECT: &str = r#"
[project]
name = "acme-brands-q3"
summary = "Q3 marketing campaign for Acme Brands product line"

[[role]]
agent = "manager"
role = "Project Lead"

[[role]]
agent = "scout"
role = "Research"

[[metric]]
name = "campaigns_active"
reporter = "manager"
type = "number"
summary = "Number of active marketing campaigns"
stale_after = "24h"

[[metric]]
name = "content_drafts_ready"
reporter = "writer"
type = "number"
summary = "Content drafts ready for review"

[[metric]]
name = "project_status"
reporter = "manager"
type = "enum"
summary = "Overall project health"
enum_values = ["on_track", "at_risk", "blocked"]
stale_after = "12h"
"#;

    fn project() -> Project {
        load(PROJECT).expect("the documented project.toml must parse")
    }

    #[test]
    fn the_declared_project_file_parses() {
        let p = project();
        assert_eq!(p.name, "acme-brands-q3");
        assert!(p.summary.starts_with("Q3 marketing"));
        assert_eq!(p.roles.len(), 2);
        assert_eq!(p.metrics.len(), 3);
        let status = p.metric("project_status").unwrap();
        assert_eq!(status.metric_type, MetricType::Enum);
        assert_eq!(status.enum_values.len(), 3);
        assert_eq!(status.stale_after_secs, Some(12 * 3_600));
    }

    #[test]
    fn a_metric_without_stale_after_is_never_stale() {
        assert_eq!(
            project()
                .metric("content_drafts_ready")
                .unwrap()
                .stale_after_secs,
            None
        );
    }

    #[test]
    fn a_reporter_needs_no_role_entry() {
        let p = project();
        assert!(!p.roles.iter().any(|r| r.agent == "writer"));
        assert!(p.referenced_agents().contains(&"writer"));
        assert_eq!(p.referenced_agents(), vec!["manager", "scout", "writer"]);
    }

    #[test]
    fn a_file_with_no_project_section_is_inactive() {
        let err = load("[[metric]]\nname = \"x\"\n").unwrap_err();
        assert_eq!(
            err,
            ProjectError::MissingField {
                field: "project".into()
            }
        );
        assert!(NO_PROJECT_SECTION.contains("inactive"));
    }

    #[test]
    fn the_required_fields_are_required() {
        for missing in ["name =", "summary =", "reporter =", "type ="] {
            let text: String = PROJECT
                .lines()
                .filter(|l| !l.starts_with(missing))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(load(&text).is_err(), "{missing} should be required");
        }
    }

    #[test]
    fn a_role_needs_both_its_fields() {
        let text = PROJECT.replace("role = \"Project Lead\"", "");
        assert_eq!(
            load(&text).unwrap_err(),
            ProjectError::MissingField {
                field: "role.role".into()
            }
        );
    }

    #[test]
    fn a_project_name_takes_hyphens_and_a_metric_name_takes_underscores() {
        assert!(check_project_name("acme-brands-q3").is_ok());
        assert!(check_project_name("acme_brands").is_err());
        assert!(check_metric_name("campaigns_active").is_ok());
        assert!(check_metric_name("campaigns-active").is_err());
        assert!(check_metric_name("Campaigns").is_err());
    }

    #[test]
    fn a_bad_name_stops_the_load() {
        let text = PROJECT.replace(
            "name = \"acme-brands-q3\"",
            "name = \"Acme Brands\"",
        );
        assert!(matches!(load(&text), Err(ProjectError::BadName { .. })));
    }

    #[test]
    fn a_duplicate_metric_is_rejected_at_load() {
        let text = format!(
            "{PROJECT}\n[[metric]]\nname = \"campaigns_active\"\nreporter = \"scout\"\ntype = \
             \"number\"\nsummary = \"again\"\n"
        );
        let err = load(&text).unwrap_err();
        assert_eq!(
            err,
            ProjectError::DuplicateMetric {
                name: "campaigns_active".into()
            }
        );
        assert!(err.to_string().contains("cannot hold two"));
    }

    #[test]
    fn an_unknown_type_names_the_six_that_exist() {
        let text = PROJECT.replace("type = \"number\"", "type = \"duration\"");
        let err = load(&text).unwrap_err();
        assert!(err.to_string().contains("number, percent, enum"), "{err}");
    }

    #[test]
    fn an_enum_without_values_is_refused() {
        let text = PROJECT.replace("enum_values = [\"on_track\", \"at_risk\", \"blocked\"]", "");
        assert_eq!(
            load(&text).unwrap_err(),
            ProjectError::EnumValuesMissing {
                metric: "project_status".into()
            }
        );
    }

    #[test]
    fn enum_values_on_a_non_enum_is_refused() {
        let text = PROJECT.replace(
            "summary = \"Content drafts ready for review\"",
            "summary = \"Content drafts ready for review\"\nenum_values = [\"a\", \"b\"]",
        );
        let err = load(&text).unwrap_err();
        assert_eq!(
            err,
            ProjectError::EnumValuesForbidden {
                metric: "content_drafts_ready".into(),
                metric_type: "number",
            }
        );
        assert!(err.to_string().contains("not enforced"));
    }

    #[test]
    fn an_unparseable_stale_after_is_refused() {
        let text = PROJECT.replace("stale_after = \"24h\"", "stale_after = \"24\"");
        let err = load(&text).unwrap_err();
        assert!(err.to_string().contains("30m, 24h, 7d"), "{err}");
    }

    #[test]
    fn a_project_with_no_metrics_at_all_is_still_a_project() {
        let bare = "[project]\nname = \"bare\"\nsummary = \"Nothing tracked yet\"\n";
        let p = load(bare).unwrap();
        assert!(p.metrics.is_empty());
        assert!(p.roles.is_empty());
    }

    #[test]
    fn broken_toml_is_reported_not_panicked_on() {
        assert!(matches!(
            load("[project\nname ="),
            Err(ProjectError::Syntax { .. })
        ));
    }

    #[test]
    fn an_uninstalled_agent_is_a_warning_not_an_error() {
        let warning = uninstalled_agent_warning("acme-brands-q3", "writer");
        assert!(warning.contains("not installed"), "{warning}");
        assert!(warning.contains("stays unreported"), "{warning}");
    }

    #[test]
    fn nothing_is_harvested() {
        assert!(NOTHING_IS_HARVESTED.contains("derives nothing"));
    }
}

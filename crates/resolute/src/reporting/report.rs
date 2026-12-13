use serde_json::Value;

use super::metric::{type_error, valid_value};
use super::project::Project;

#[derive(Clone, Debug, PartialEq)]
pub struct ReportCall {
    pub metric: String,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Accepted {
    pub metric: String,
    pub value: Value,
    pub project: String,
    pub reporter: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReportError {
    NoProject,
    NoAgentIdentity,
    UnknownMetric {
        metric: String,
    },
    NotTheReporter {
        agent: String,
        metric: String,
        reporter: String,
    },
    TypeMismatch {
        message: String,
    },
}

impl std::fmt::Display for ReportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReportError::NoProject => write!(
                f,
                "No project definition found: this folder has no .resolute/project.toml. \
                 Create .resolute/project.toml here (the operator or the agent writes it); a \
                 project made on the Projects page has one from the start, and the session \
                 reports against it from the operator's next prompt. The manual explains this under \"The project definition\"."
            ),
            ReportError::NoAgentIdentity => write!(
                f,
                "Report tool requires an agent identity. Start session with --agent."
            ),
            ReportError::UnknownMetric { metric } => write!(
                f,
                "Metric '{metric}' not defined in project.toml. The operator or the agent \
                 declares it there in a `[[metric]]` entry with its name, type, summary and \
                 reporter, and the session reports it from the operator's next prompt. The \
                 manual explains this under \"The project definition\"."
            ),
            ReportError::NotTheReporter {
                agent,
                metric,
                reporter,
            } => write!(
                f,
                "Agent '{agent}' is not the declared reporter for metric '{metric}'. Reporter: \
                 '{reporter}'."
            ),
            ReportError::TypeMismatch { message } => write!(f, "{message}"),
        }
    }
}

pub fn validate(
    project: Option<&Project>,
    agent: Option<&str>,
    call: &ReportCall,
) -> Result<Accepted, ReportError> {
    let Some(project) = project else {
        return Err(ReportError::NoProject);
    };
    let Some(agent) = agent else {
        return Err(ReportError::NoAgentIdentity);
    };
    let Some(metric) = project.metric(&call.metric) else {
        return Err(ReportError::UnknownMetric {
            metric: call.metric.clone(),
        });
    };
    if metric.reporter != agent {
        return Err(ReportError::NotTheReporter {
            agent: agent.to_string(),
            metric: metric.name.clone(),
            reporter: metric.reporter.clone(),
        });
    }
    if !valid_value(metric.metric_type, &metric.enum_values, &call.value) {
        return Err(ReportError::TypeMismatch {
            message: type_error(&metric.name, metric.metric_type, &call.value),
        });
    }
    Ok(Accepted {
        metric: metric.name.clone(),
        value: call.value.clone(),
        project: project.name.clone(),
        reporter: agent.to_string(),
    })
}

pub const EVENT_TYPE: &str = "metric_reported";

pub fn action_class() -> crate::tools::ToolClass {
    crate::tools::ToolClass::Write
}

pub const NO_SANDBOX_SCOPES: &str = "The Report tool needs no filesystem, network or exec scope: the daemon performs every file \
     operation, the same way it proxies the memory tool.";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn project() -> Project {
        super::super::project::load(
            r#"
[project]
name = "acme-brands-q3"
summary = "Q3 campaign"

[[metric]]
name = "campaigns_active"
reporter = "manager"
type = "number"
summary = "Active campaigns"

[[metric]]
name = "project_status"
reporter = "manager"
type = "enum"
summary = "Health"
enum_values = ["on_track", "at_risk", "blocked"]
"#,
        )
        .unwrap()
    }

    fn call(metric: &str, value: Value) -> ReportCall {
        ReportCall {
            metric: metric.into(),
            value,
        }
    }

    #[test]
    fn a_valid_report_is_accepted_with_its_project_and_reporter() {
        let accepted = validate(
            Some(&project()),
            Some("manager"),
            &call("campaigns_active", json!(5)),
        )
        .unwrap();
        assert_eq!(accepted.metric, "campaigns_active");
        assert_eq!(accepted.value, json!(5));
        assert_eq!(accepted.project, "acme-brands-q3");
        assert_eq!(accepted.reporter, "manager");
    }

    #[test]
    fn no_project_file_is_the_first_thing_reported() {
        let err = validate(None, Some("manager"), &call("anything", json!(1))).unwrap_err();
        assert_eq!(err, ReportError::NoProject);
        let said = err.to_string();
        assert!(
            said.starts_with("No project definition found")
                && said.contains(".resolute/project.toml")
                && said.contains("under \"The project definition\""),
            "a missing project definition does not name the file and the manual section that shows its fields: {said}"
        );
    }

    #[test]
    fn a_session_with_no_agent_identity_cannot_report() {
        let err =
            validate(Some(&project()), None, &call("campaigns_active", json!(5))).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Report tool requires an agent identity. Start session with --agent."
        );
    }

    #[test]
    fn an_undefined_metric_names_itself() {
        let err = validate(
            Some(&project()),
            Some("manager"),
            &call("made_up_metric", json!(5)),
        )
        .unwrap_err();
        let said = err.to_string();
        assert!(
            said.starts_with("Metric 'made_up_metric' not defined in project.toml.")
                && said.contains("`[[metric]]`")
                && said.contains("under \"The project definition\""),
            "an undeclared metric does not say how to declare it and where the manual shows it: {said}"
        );
    }

    #[test]
    fn only_the_declared_reporter_may_report_a_metric() {
        let err = validate(
            Some(&project()),
            Some("scout"),
            &call("campaigns_active", json!(5)),
        )
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "Agent 'scout' is not the declared reporter for metric 'campaigns_active'. Reporter: \
             'manager'."
        );
    }

    #[test]
    fn a_value_of_the_wrong_type_is_refused() {
        let err = validate(
            Some(&project()),
            Some("manager"),
            &call("campaigns_active", json!("five")),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("does not match type 'number'"),
            "{err}"
        );
    }

    #[test]
    fn an_enum_value_outside_its_list_is_refused() {
        assert!(
            validate(
                Some(&project()),
                Some("manager"),
                &call("project_status", json!("fine"))
            )
            .is_err()
        );
        assert!(
            validate(
                Some(&project()),
                Some("manager"),
                &call("project_status", json!("on_track"))
            )
            .is_ok()
        );
    }

    #[test]
    fn the_validations_run_in_the_declared_order() {
        assert_eq!(
            validate(None, None, &call("made_up", json!("wrong type"))),
            Err(ReportError::NoProject)
        );
        assert_eq!(
            validate(Some(&project()), None, &call("made_up", json!(1))),
            Err(ReportError::NoAgentIdentity)
        );
        assert!(matches!(
            validate(Some(&project()), Some("scout"), &call("made_up", json!(1))),
            Err(ReportError::UnknownMetric { .. })
        ));
    }

    #[test]
    fn reporting_is_a_write_class_action_with_no_sandbox_scopes() {
        assert_eq!(action_class(), crate::tools::ToolClass::Write);
        assert!(NO_SANDBOX_SCOPES.contains("no filesystem, network or exec scope"));
        assert_eq!(EVENT_TYPE, "metric_reported");
        assert_eq!(
            crate::events::lookup(EVENT_TYPE).map(|schema| schema.category),
            Some("Project Management"),
            "the reporting event is not filed under the category the scoreboard reads"
        );
    }
}

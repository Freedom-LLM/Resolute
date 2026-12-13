use crate::skills::Trust;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependency {
    pub kind: String,
    pub name: String,
    pub range: String,
}

impl Dependency {
    pub fn parse(raw: &str) -> Option<Dependency> {
        let (kind, rest) = raw.split_once(':')?;
        if !crate::skills::manifest::DEPENDENCY_TYPES.contains(&kind) {
            return None;
        }
        let (name, range) = rest.rsplit_once('@')?;
        if name.is_empty() || crate::contribution::requires::Range::parse(range).is_err() {
            return None;
        }
        Some(Dependency {
            kind: kind.to_string(),
            name: name.to_string(),
            range: range.to_string(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BundleResolution {
    Satisfied,
    Missing(Vec<Dependency>),
}

pub fn resolve_bundle(dependencies: &[Dependency], present: &[String]) -> BundleResolution {
    let missing: Vec<Dependency> = dependencies
        .iter()
        .filter(|d| !present.contains(&format!("{}:{}", d.kind, d.name)))
        .cloned()
        .collect();
    if missing.is_empty() {
        BundleResolution::Satisfied
    } else {
        BundleResolution::Missing(missing)
    }
}

pub fn companion_trust(_agent_trust: Trust, companion_trust: Trust) -> Trust {
    companion_trust
}

pub fn update_auto_updates_companions() -> bool {
    false
}

pub fn companion_out_of_range_warning(dependency: &Dependency, installed: &str) -> String {
    format!(
        "Companion `{}:{}` is at {installed}, outside the agent's declared range {}. The daemon \
         does not update companions; they are independent packages.",
        dependency.kind, dependency.name, dependency.range
    )
}

pub const NO_EVAL_GATE: &str = "Freedom LLM publishes no score for an agent. An agent is a role, a persona and a toolset \
     assembled for a purpose only its operator knows, so there is no evaluation gate and no \
     curated task suite. Compare directly: run the task with the agent, then run it with the \
     plain model, and judge which served the purpose better. Publication requires documentation, \
     not a score.";

pub fn uninstall_deletes_memory() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dependency(kind: &str, name: &str) -> Dependency {
        Dependency {
            kind: kind.into(),
            name: name.into(),
            range: "^1.0".into(),
        }
    }

    #[test]
    fn a_dependency_parses_into_type_name_and_range() {
        assert_eq!(
            Dependency::parse("skill:arxiv-search@^1.0"),
            Some(dependency("skill", "arxiv-search"))
        );
        assert_eq!(
            Dependency::parse("mode:deep-reasoning@^1.0"),
            Some(dependency("mode", "deep-reasoning"))
        );
    }

    #[test]
    fn the_version_splits_from_the_right() {
        let parsed = Dependency::parse("mcp:scope@team/server@>=1.2").unwrap();
        assert_eq!(parsed.name, "scope@team/server");
        assert_eq!(parsed.range, ">=1.2");
    }

    #[test]
    fn an_unknown_or_malformed_dependency_is_refused() {
        for bad in [
            "agent:analyst@^1.0",
            "skill:arxiv-search",
            "skill:@^1.0",
            "arxiv-search@^1.0",
            "skill:name@",
            "skill:name@banana",
            "skill:name@>=nine",
        ] {
            assert_eq!(Dependency::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_already_installed_bundle_needs_nothing() {
        let deps = vec![dependency("skill", "arxiv-search")];
        assert_eq!(
            resolve_bundle(&deps, &["skill:arxiv-search".to_string()]),
            BundleResolution::Satisfied
        );
    }

    #[test]
    fn a_companion_that_is_not_on_the_machine_aborts_the_whole_install() {
        let deps = vec![dependency("skill", "nowhere-to-be-found")];
        assert_eq!(
            resolve_bundle(&deps, &[]),
            BundleResolution::Missing(deps.clone())
        );
    }

    #[test]
    fn every_absent_companion_is_reported_not_just_the_first() {
        let deps = vec![
            dependency("skill", "arxiv-search"),
            dependency("mode", "nowhere"),
        ];
        assert_eq!(
            resolve_bundle(&deps, &["skill:arxiv-search".to_string()]),
            BundleResolution::Missing(vec![dependency("mode", "nowhere")])
        );
        assert_eq!(resolve_bundle(&deps, &[]), BundleResolution::Missing(deps));
    }

    #[test]
    fn an_empty_bundle_is_satisfied() {
        assert_eq!(resolve_bundle(&[], &[]), BundleResolution::Satisfied);
    }

    #[test]
    fn a_bundle_never_launders_a_companions_trust() {
        assert_eq!(
            companion_trust(Trust::CoreVerified, Trust::Unverified),
            Trust::Unverified
        );
        assert_eq!(
            companion_trust(Trust::Unverified, Trust::CoreVerified),
            Trust::CoreVerified
        );
    }

    #[test]
    fn updating_an_agent_leaves_its_companions_alone() {
        assert!(!update_auto_updates_companions());
        let warning = companion_out_of_range_warning(&dependency("skill", "arxiv-search"), "2.1.0");
        assert!(warning.contains("2.1.0"), "{warning}");
        assert!(warning.contains("independent packages"), "{warning}");
    }

    #[test]
    fn uninstalling_an_agent_keeps_its_memory() {
        assert!(!uninstall_deletes_memory());
    }
}

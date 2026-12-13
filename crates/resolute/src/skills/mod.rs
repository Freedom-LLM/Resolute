pub mod builtin;
pub mod disclosure;
pub mod eligibility;
pub mod fence;
pub mod evals;
pub mod hooks;
pub mod install;
pub mod invoke;
pub mod manifest;
pub mod pins;
pub mod report;
pub mod resolution;
pub mod signing;
pub mod triggers;

pub static RESERVED_COMMANDS: &[&str] = &[
    "mode",
    "model",
    "context",
    "memory",
    "plan",
    "prompt",
    "unlock",
    "mcp-prompt",
    "hooks",
    "skills",
    "sessions",
    "attach",
    "resume",
    "log",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Trust {
    CoreVerified,
    Community,
    BuiltIn,
    Local,
    Unverified,
}

impl Trust {
    pub fn as_str(self) -> &'static str {
        match self {
            Trust::CoreVerified => "core-verified",
            Trust::Community => "community",
            Trust::BuiltIn => "built-in",
            Trust::Local => "local",
            Trust::Unverified => "unverified",
        }
    }

    pub fn parse(raw: &str) -> Option<Trust> {
        Some(match raw {
            "core-verified" => Trust::CoreVerified,
            "community" => Trust::Community,
            "built-in" => Trust::BuiltIn,
            "local" => Trust::Local,
            "unverified" => Trust::Unverified,
            _ => return None,
        })
    }

    pub fn is_vouched_for(self) -> bool {
        matches!(self, Trust::CoreVerified | Trust::Community | Trust::BuiltIn)
    }

    pub fn installs_by_default(self) -> bool {
        self != Trust::Unverified
    }

    pub fn may_auto_load(self) -> bool {
        self != Trust::Unverified
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tier_round_trips() {
        for trust in [
            Trust::CoreVerified,
            Trust::Community,
            Trust::BuiltIn,
            Trust::Local,
            Trust::Unverified,
        ] {
            assert_eq!(Trust::parse(trust.as_str()), Some(trust));
        }
        assert_eq!(Trust::parse("trusted-ish"), None);
    }

    #[test]
    fn a_package_with_no_publisher_still_loads_on_the_machine_that_holds_it() {
        for trust in [Trust::BuiltIn, Trust::Local] {
            assert!(trust.may_auto_load(), "{trust:?}");
            assert!(trust.installs_by_default(), "{trust:?}");
        }
    }

    #[test]
    fn core_verified_sorts_ahead_of_community_ahead_of_unverified() {
        let mut tiers = vec![
            Trust::Unverified,
            Trust::Local,
            Trust::CoreVerified,
            Trust::BuiltIn,
            Trust::Community,
        ];
        tiers.sort();
        assert_eq!(
            tiers,
            vec![
                Trust::CoreVerified,
                Trust::Community,
                Trust::BuiltIn,
                Trust::Local,
                Trust::Unverified
            ]
        );
    }

    #[test]
    fn unverified_skills_do_not_auto_install_or_auto_load() {
        assert!(!Trust::Unverified.installs_by_default());
        assert!(!Trust::Unverified.may_auto_load());
        for trust in [Trust::CoreVerified, Trust::Community] {
            assert!(trust.installs_by_default(), "{trust:?}");
            assert!(trust.may_auto_load(), "{trust:?}");
        }
    }

    #[test]
    fn the_reserved_commands_cover_the_built_in_surface() {
        for command in [
            "mode", "context", "memory", "plan", "unlock", "hooks", "skills",
        ] {
            assert!(RESERVED_COMMANDS.contains(&command), "{command}");
        }
    }
}

pub mod apply;
pub mod compat;
pub mod config_check;
pub mod release;
pub mod service;
pub mod space;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    pub fn parse(raw: &str) -> Option<Version> {
        let trimmed = raw.trim().trim_start_matches('v');
        let core = trimmed.split(['-', '+']).next().filter(|s| !s.is_empty())?;
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next().unwrap_or("0").parse().ok()?;
        let patch = parts.next().unwrap_or("0").parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Version {
            major,
            minor,
            patch,
        })
    }

    pub fn current() -> Version {
        Version::parse(env!("CARGO_PKG_VERSION")).expect("the crate version should parse")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckResult {
    Available { latest: String, current: String },
    UpToDate { current: String },
    NoLocation,
    Unanswered { why: String },
}

impl CheckResult {
    pub fn message(&self) -> String {
        match self {
            CheckResult::Available { latest, current } => format!(
                "Version {latest} is available (this is {current}). `resolute update` installs it."
            ),
            CheckResult::UpToDate { current } => format!("Resolute is up to date (v{current})."),
            CheckResult::NoLocation => "This build checks nowhere for updates: it carries no release location, \
                 so it has no address to ask. A signed release carries one; a build from source is updated \
                 from source."
                .to_string(),
            CheckResult::Unanswered { why } => format!("The release location did not say which version is newest: {why}. The operator should retry `resolute update check` after repairing the reported problem; the Resolute maintainer must repair missing or invalid release assets."),
        }
    }
}

pub fn check(source: &mut dyn release::Source, location: Option<&str>, current: &str) -> CheckResult {
    let Some(location) = location else {
        return CheckResult::NoLocation;
    };
    match release::latest(source, location) {
        Ok(latest) if release::is_newer(&latest, current) == Some(true) => CheckResult::Available { latest, current: current.to_string() },
        Ok(_) => CheckResult::UpToDate { current: current.to_string() },
        Err(why) => CheckResult::Unanswered { why },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct At(&'static str);
    impl release::Source for At {
        fn read_text(&mut self, _: &str) -> Result<String, String> {
            Ok(self.0.to_string())
        }
        fn read_bytes(&mut self, url: &str) -> Result<Vec<u8>, String> {
            panic!("a check downloaded {url}")
        }
    }

    struct Silent;
    impl release::Source for Silent {
        fn read_text(&mut self, url: &str) -> Result<String, String> {
            Err(format!("{url} did not answer"))
        }
        fn read_bytes(&mut self, url: &str) -> Result<Vec<u8>, String> {
            panic!("a check downloaded {url}")
        }
    }

    const HOST: Option<&str> = Some("https://releases.example");

    fn v(raw: &str) -> Version {
        Version::parse(raw).unwrap()
    }

    #[test]
    fn versions_parse_with_and_without_the_tag_prefix() {
        assert_eq!(v("0.1.0"), v("v0.1.0"));
        assert_eq!(
            v("1.2.3"),
            Version {
                major: 1,
                minor: 2,
                patch: 3
            }
        );
    }

    #[test]
    fn short_versions_fill_in_zeros() {
        assert_eq!(v("1"), v("1.0.0"));
        assert_eq!(v("1.2"), v("1.2.0"));
    }

    #[test]
    fn a_prerelease_suffix_does_not_break_parsing() {
        assert_eq!(v("0.2.0-rc1"), v("0.2.0"));
        assert_eq!(v("0.2.0+build7"), v("0.2.0"));
    }

    #[test]
    fn nonsense_does_not_parse() {
        for raw in ["", "v", "abc", "1.2.3.4", "1.x.0"] {
            assert!(Version::parse(raw).is_none(), "{raw:?} should not parse");
        }
    }

    #[test]
    fn ordering_is_numeric_not_lexical() {
        assert!(v("0.10.0") > v("0.9.0"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert!(v("0.1.10") > v("0.1.9"));
    }

    #[test]
    fn a_newer_release_names_both_versions_and_the_command() {
        let result = check(&mut At("0.2.0\n"), HOST, "0.1.0");
        assert_eq!(result.message(), "Version 0.2.0 is available (this is 0.1.0). `resolute update` installs it.");
    }

    #[test]
    fn a_release_is_newer_than_its_own_candidate() {
        assert!(matches!(check(&mut At("0.8.2"), HOST, "0.8.2-RC1"), CheckResult::Available { .. }));
        assert!(matches!(check(&mut At("0.8.2-RC1"), HOST, "0.8.2"), CheckResult::UpToDate { .. }));
    }

    #[test]
    fn the_same_version_reports_up_to_date() {
        let result = check(&mut At("0.1.0"), HOST, "0.1.0");
        assert_eq!(result.message(), "Resolute is up to date (v0.1.0).");
    }

    #[test]
    fn an_older_published_version_is_not_an_update() {
        assert!(matches!(check(&mut At("0.1.0"), HOST, "0.2.0"), CheckResult::UpToDate { .. }));
    }

    #[test]
    fn a_build_with_no_location_asks_nobody() {
        let said = check(&mut Silent, None, "0.1.0").message();
        assert!(said.contains("checks nowhere for updates"), "{said}");
        assert!(!said.contains("network"), "{said}");
    }

    #[test]
    fn a_location_that_does_not_answer_says_so() {
        let result = check(&mut Silent, HOST, "0.1.0");
        assert!(matches!(&result, CheckResult::Unanswered { why } if why.contains("latest.txt")), "{result:?}");
    }

    #[test]
    fn the_crate_version_parses() {
        assert_eq!(Version::current(), v(env!("CARGO_PKG_VERSION")));
    }
}

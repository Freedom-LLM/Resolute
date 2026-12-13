#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    pub fn parse(raw: &str) -> Option<Version> {
        let core = raw.split(['-', '+']).next()?;
        let mut parts = core.split('.');
        Some(Version {
            major: parts.next()?.parse().ok()?,
            minor: parts.next().unwrap_or("0").parse().ok()?,
            patch: parts.next().unwrap_or("0").parse().ok()?,
        })
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically_not_alphabetically() {
        assert!(Version::parse("1.10.0").unwrap() > Version::parse("1.9.0").unwrap());
        assert!(Version::parse("2.0.0").unwrap() > Version::parse("1.99.99").unwrap());
        assert_eq!(
            Version::parse("1.2.0").unwrap(),
            Version::parse("1.2.0").unwrap()
        );
    }

    #[test]
    fn a_prerelease_suffix_parses_to_its_release_triple() {
        assert_eq!(
            Version::parse("1.2.0-beta.1").unwrap(),
            Version::parse("1.2.0").unwrap()
        );
    }

    #[test]
    fn a_malformed_version_is_not_silently_zero() {
        assert_eq!(Version::parse("banana"), None);
        assert_eq!(Version::parse(""), None);
    }
}

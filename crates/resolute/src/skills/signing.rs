use super::Trust;

pub const SIGNATURE_FILE: &str = crate::contribution::SIGNATURE_FILE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyMatch {
    Embedded,
    KnownCommunity,
    None,
}

pub fn classify(key_match: KeyMatch) -> Trust {
    match key_match {
        KeyMatch::Embedded => Trust::CoreVerified,
        KeyMatch::KnownCommunity => Trust::Community,
        KeyMatch::None => Trust::Unverified,
    }
}

pub fn may_install(trust: Trust, allow_unverified: bool) -> bool {
    trust.installs_by_default() || allow_unverified
}

pub fn unverified_warning(name: &str) -> String {
    format!(
        "[WARNING: skill {name} is unsigned/unverified. No signing key recognized. Installing \
         at your own risk.]"
    )
}

pub fn confirmation_accepted(name: &str, typed: &str) -> bool {
    typed.trim() == name
}

pub fn verification_failed(name: &str) -> String {
    format!(
        "[skill {name}: signature verification failed. Package discarded, nothing was installed.]"
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclaredFile {
    pub path: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntegrityError {
    MissingFile { path: String },
    HashMismatch { path: String },
}

pub fn verify_contents(
    declared: &[DeclaredFile],
    actual: &[(String, String)],
) -> Result<(), IntegrityError> {
    for file in declared {
        let Some((_, hash)) = actual.iter().find(|(path, _)| *path == file.path) else {
            return Err(IntegrityError::MissingFile {
                path: file.path.clone(),
            });
        };
        if *hash != file.sha256 {
            return Err(IntegrityError::HashMismatch {
                path: file.path.clone(),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_signature_decides_the_tier_and_nothing_else_feeds_it() {
        assert_eq!(classify(KeyMatch::Embedded), Trust::CoreVerified);
        assert_eq!(classify(KeyMatch::KnownCommunity), Trust::Community);
        assert_eq!(classify(KeyMatch::None), Trust::Unverified);
    }

    #[test]
    fn an_unsigned_package_is_unverified_however_it_arrived() {
        assert_eq!(classify(KeyMatch::None), Trust::Unverified);
    }

    #[test]
    fn unverified_needs_an_explicit_override() {
        assert!(!may_install(Trust::Unverified, false));
        assert!(may_install(Trust::Unverified, true));
        for trust in [Trust::CoreVerified, Trust::Community] {
            assert!(may_install(trust, false), "{trust:?}");
        }
    }

    #[test]
    fn the_unverified_warning_says_what_it_is_risking() {
        let warning = unverified_warning("sketchy-skill");
        assert!(warning.contains("sketchy-skill"));
        assert!(warning.contains("No signing key recognized"));
        assert!(warning.contains("at your own risk"));
    }

    #[test]
    fn confirming_an_unverified_install_means_typing_the_name() {
        assert!(confirmation_accepted("repo-triage", "repo-triage"));
        assert!(confirmation_accepted("repo-triage", " repo-triage \n"));
        assert!(!confirmation_accepted("repo-triage", "y"));
        assert!(!confirmation_accepted("repo-triage", "yes"));
        assert!(!confirmation_accepted("repo-triage", ""));
    }

    #[test]
    fn a_package_matching_its_manifest_verifies() {
        let declared = vec![DeclaredFile {
            path: "SKILL.md".into(),
            sha256: "abc123".into(),
        }];
        let actual = vec![("SKILL.md".to_string(), "abc123".to_string())];
        assert!(verify_contents(&declared, &actual).is_ok());
    }

    #[test]
    fn tampering_with_a_file_fails_verification() {
        let declared = vec![DeclaredFile {
            path: "SKILL.md".into(),
            sha256: "abc123".into(),
        }];
        let actual = vec![("SKILL.md".to_string(), "tampered".to_string())];
        assert_eq!(
            verify_contents(&declared, &actual),
            Err(IntegrityError::HashMismatch {
                path: "SKILL.md".into()
            })
        );
    }

    #[test]
    fn a_declared_file_that_is_missing_fails_verification() {
        let declared = vec![DeclaredFile {
            path: "evals/case1.toml".into(),
            sha256: "abc".into(),
        }];
        assert_eq!(
            verify_contents(&declared, &[]),
            Err(IntegrityError::MissingFile {
                path: "evals/case1.toml".into()
            })
        );
    }

    #[test]
    fn verification_failure_discards_the_package() {
        let message = verification_failed("repo-triage");
        assert!(message.contains("discarded"), "{message}");
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Compat {
    Current,
    Unsupported { found: u32, supported: u32 },
    TooNew { found: u32, supported: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Store {
    SessionLog,
    PromptLibrary,
}

impl Store {
    pub fn too_new_message(&self, found: u32, supported: u32) -> String {
        match self {
            Store::SessionLog => format!(
                "Session log format v{found} is newer than this binary supports \
                 (v{supported}). The operator must update Resolute to read these sessions."
            ),
            Store::PromptLibrary => format!(
                "Prompt library schema v{found} is newer than this binary supports \
                 (v{supported}). The operator must update Resolute."
            ),
        }
    }

    pub fn unsupported_message(&self, found: u32, supported: u32) -> String {
        let store = match self { Store::SessionLog => "Session log", Store::PromptLibrary => "Prompt library" };
        let remedy = match self { Store::SessionLog => "Back up and move the session directory aside, then start a new session.", Store::PromptLibrary => "Back up the file and move it aside before creating a new store." };
        format!("{store} format v{found} is unsupported; this build requires v{supported}. The operator must follow this repair: {remedy} No conversion was performed.")
    }
}

pub fn check(found: u32, supported: u32) -> Compat {
    match found.cmp(&supported) {
        std::cmp::Ordering::Equal => Compat::Current,
        std::cmp::Ordering::Less => Compat::Unsupported {
            found,
            supported,
        },
        std::cmp::Ordering::Greater => Compat::TooNew { found, supported },
    }
}

pub fn gate(store: Store, found: u32, supported: u32) -> Result<Compat, String> {
    match check(found, supported) {
        Compat::TooNew { found, supported } => Err(store.too_new_message(found, supported)),
        Compat::Unsupported { found, supported } => Err(store.unsupported_message(found, supported)),
        ok => Ok(ok),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_matching_version_is_current() {
        assert_eq!(check(1, 1), Compat::Current);
        assert_eq!(gate(Store::SessionLog, 1, 1), Ok(Compat::Current));
    }

    #[test]
    fn a_different_format_is_refused_with_a_remedy() {
        let why = gate(Store::PromptLibrary, 1, 2).unwrap_err();
        assert!(why.contains("v1") && why.contains("v2") && why.contains("move"), "{why}");
    }

    #[test]
    fn a_newer_session_log_refuses_startup_with_the_declared_sentence() {
        let err = gate(Store::SessionLog, 2, 1).expect_err("should refuse");
        assert_eq!(
            err,
            "Session log format v2 is newer than this binary supports (v1). \
             The operator must update Resolute to read these sessions."
        );
    }

    #[test]
    fn a_newer_prompt_schema_refuses_startup_with_the_declared_sentence() {
        let err = gate(Store::PromptLibrary, 3, 2).expect_err("should refuse");
        assert_eq!(
            err,
            "Prompt library schema v3 is newer than this binary supports (v2). \
             The operator must update Resolute."
        );
    }

    #[test]
    fn a_downgrade_is_never_silently_tolerated() {
        for found in 2..=10 {
            assert!(
                gate(Store::SessionLog, found, 1).is_err(),
                "v{found} against a v1 binary must refuse"
            );
        }
    }

}

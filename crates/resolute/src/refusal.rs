#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    said: String,
    side: Side,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Side {
    Caller,
    Daemon,
    Undetermined,
    Counterparty(String),
}

impl Refusal {
    pub fn of_the_caller(said: impl Into<String>) -> Refusal {
        Refusal {
            said: said.into(),
            side: Side::Caller,
        }
    }

    pub fn of_the_daemon(said: impl Into<String>) -> Refusal {
        Refusal {
            said: said.into(),
            side: Side::Daemon,
        }
    }

    pub fn of_the_counterparty(party: impl Into<String>, said: impl Into<String>) -> Refusal {
        Refusal {
            said: said.into(),
            side: Side::Counterparty(party.into()),
        }
    }

    pub(crate) fn undetermined(said: impl Into<String>) -> Self {
        Self { said: said.into(), side: Side::Undetermined }
    }

    pub(crate) fn after_writes(mut self, fields: &[String]) -> Self {
        self.said = self.said.replace("Nothing was written", "This step did not complete").replace("Nothing was saved", "This step did not complete");
        let saved = if fields.is_empty() { "No earlier field write completed".to_string() } else { format!("Already saved: {}", fields.join(", ")) };
        self.said = format!("{saved}. {} The operator inspects Settings > Providers and the named configuration/secrets files, repairs the reported access or storage failure and saves the intended connection again. Default-model cleanup may also have removed an incomplete model connection. The failed step may have partially reached disk; preserve any rollback diagnostic. If the cause is unclear, report it to the Resolute maintainer. Do not expose credential values.", self.said);
        self
    }

    pub fn message(&self) -> &str {
        &self.said
    }

    pub fn is_the_callers_fault(&self) -> bool {
        self.side == Side::Caller
    }

    pub fn told(&self) -> String {
        match &self.side {
            Side::Caller | Side::Undetermined => self.said.clone(),
            Side::Daemon => format!("{} {THE_DAEMONS_FAULT}", self.said),
            Side::Counterparty(party) => format!("{} {}", self.said, between_here_and(party)),
        }
    }
}

pub const THE_DAEMONS_FAULT: &str =
    "This is a fault on Resolute's side, not a mistake in what was asked.";

pub fn between_here_and(party: &str) -> String {
    format!(
        "The failure is between here and {party}, not in Resolute and not in what was \
         asked; try again later."
    )
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_writes_never_claim_the_whole_request_wrote_nothing() {
        for reason in ["Nothing was written.", "Nothing was written, and the file needs repair.", "Nothing was saved.", "Nothing was saved, because this step failed."] {
            let failed = Refusal::of_the_caller(reason).after_writes(&["providers.remote.base_url".into()]);
            let said = failed.told();
            assert!(said.contains("Already saved: providers.remote.base_url") && said.contains("This step did not complete"), "{said}");
            assert!(!said.contains("Nothing was written") && !said.contains("Nothing was saved"), "{said}");
            assert_eq!(Refusal::of_the_caller(reason).told(), reason);
        }
    }

    #[test]
    fn partial_writes_do_not_claim_nothing_was_written_before_a_comma_or_period() {
        for claim in ["Nothing was written", "Nothing was saved"] {
            for ending in [".", ", and the record was left intact."] {
                let refused = Refusal::of_the_caller(format!("{claim}{ending}"))
                    .after_writes(&["providers.endpoint.base_url".to_string()]);
                let said = refused.told();
                assert!(said.contains("Already saved: providers.endpoint.base_url"), "{said}");
                assert!(said.contains(&format!("This step did not complete{ending}")), "{said}");
                assert!(!said.contains(claim), "{said}");
                assert!(refused.is_the_callers_fault());
            }
        }
    }

    #[test]
    fn each_side_is_told_as_its_own() {
        let caller = Refusal::of_the_caller("No such session.");
        assert_eq!(caller.told(), "No such session.");
        assert!(caller.is_the_callers_fault() && !caller.told().ends_with(THE_DAEMONS_FAULT));

        let daemon = Refusal::of_the_daemon("The log cannot be read.");
        assert!(daemon.told().ends_with(THE_DAEMONS_FAULT), "{}", daemon.told());
        assert!(daemon.told().ends_with(THE_DAEMONS_FAULT) && !daemon.is_the_callers_fault());

        let platform = Refusal::of_the_counterparty("Telegram", "Telegram returned 502 Bad Gateway.");
        let told = platform.told();
        assert!(!told.contains(THE_DAEMONS_FAULT), "{told}");
        assert!(told.contains("between here and Telegram"), "{told}");
        assert!(!platform.is_the_callers_fault() && !platform.told().ends_with(THE_DAEMONS_FAULT));
        assert_eq!(platform.message(), "Telegram returned 502 Bad Gateway.");
    }
}

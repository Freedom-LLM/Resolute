#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Critical,
    High,
    Medium,
    Low,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Critical => "critical",
            Severity::High => "high",
            Severity::Medium => "medium",
            Severity::Low => "low",
        }
    }

    pub fn parse(raw: &str) -> Option<Severity> {
        Some(match raw.trim().to_ascii_lowercase().as_str() {
            "critical" => Severity::Critical,
            "high" => Severity::High,
            "medium" => Severity::Medium,
            "low" => Severity::Low,
            _ => return None,
        })
    }

    pub fn examples(self) -> &'static str {
        match self {
            Severity::Critical => "Sandbox escape, remote code execution, secret exfiltration",
            Severity::High => "Privilege escalation, data loss",
            Severity::Medium => "DoS, information leak (non-secret)",
            Severity::Low => "UI issues, minor info leak",
        }
    }

    pub fn fix_deadline_days(self) -> Option<u32> {
        match self {
            Severity::Critical | Severity::High => Some(30),
            Severity::Medium => Some(90),
            Severity::Low => None,
        }
    }
}

pub static SEVERITIES: &[Severity] = &[
    Severity::Critical,
    Severity::High,
    Severity::Medium,
    Severity::Low,
];

pub const ACKNOWLEDGMENT_HOURS: u32 = 48;

pub const ASSESSMENT_DAYS: u32 = 7;

pub const DISCLOSURE_DEADLINE_DAYS: u32 = 90;

pub const BUG_BOUNTY: bool = false;

pub const SECURITY_MAILBOX: &str = "security";

pub const SAFE_HARBOR: &str = "Freedom LLM will not pursue legal action against researchers who report \
     vulnerabilities in good faith, follow coordinated disclosure, and do not exploit the \
     vulnerability.";

pub static PROCESS: &[&str] = &[
    "Reporter sends vulnerability details to the security mailbox.",
    "Freedom LLM acknowledges and classifies severity.",
    "Freedom LLM develops a fix or mitigation.",
    "Fix is released in next version.",
    "Public disclosure after release (with credit to reporter if desired).",
    "If no fix within 90 days, public disclosure with mitigation guidance.",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub id: String,
    pub severity: Option<Severity>,
    pub acknowledged_hours: Option<u32>,
    pub assessed_days: Option<u32>,
    pub fixed_days: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Breach {
    Acknowledgment,
    Assessment,
    Fix { severity: Severity, days: u32 },
    DisclosureDue,
}

impl Report {
    pub fn overdue(&self, elapsed_days: u32) -> Vec<Breach> {
        let mut breaches = Vec::new();
        let acknowledged = self
            .acknowledged_hours
            .is_some_and(|h| h <= ACKNOWLEDGMENT_HOURS);
        if !acknowledged && elapsed_days * 24 > ACKNOWLEDGMENT_HOURS {
            breaches.push(Breach::Acknowledgment);
        }
        let assessed = self.assessed_days.is_some_and(|d| d <= ASSESSMENT_DAYS);
        if !assessed && elapsed_days > ASSESSMENT_DAYS {
            breaches.push(Breach::Assessment);
        }
        if self.fixed_days.is_none() {
            if let Some(severity) = self.severity
                && let Some(deadline) = severity.fix_deadline_days()
                && elapsed_days > deadline
            {
                breaches.push(Breach::Fix {
                    severity,
                    days: deadline,
                });
            }
            if elapsed_days > DISCLOSURE_DEADLINE_DAYS {
                breaches.push(Breach::DisclosureDue);
            }
        }
        breaches
    }

    pub fn may_disclose(&self, elapsed_days: u32) -> bool {
        self.fixed_days.is_some() || elapsed_days > DISCLOSURE_DEADLINE_DAYS
    }
}

pub const HEADER: &str = "This file is generated from `crates/resolute/src/security/disclosure.rs` and `crates/resolute/src/security/threat.rs`. Editing it here changes nothing the software does: change those constants and regenerate with `cargo test --lib regenerate_security_md -- --ignored`, so the published policy and the checks that enforce it cannot drift apart.";

pub const DOMAIN: &str = "freedomllm.ai";

pub fn published() -> Option<String> {
    std::fs::read_to_string(security_md_path()?).ok()
}

fn security_md_path() -> Option<std::path::PathBuf> {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(|root| root.join("SECURITY.md"))
}

pub fn security_md(domain: &str) -> String {
    let mut out = String::from(
        "# Security Policy\n\n\
         Resolute is open source (AGPL v3.0). Security vulnerabilities are taken \
         seriously.\n\n\
         ## Reporting\n\n",
    );
    out.push_str(&format!(
        "- Email: {SECURITY_MAILBOX}@{domain}\n\
         - No PGP key is published for this project. Send what you can in plain text \
         and say if the detail needs a channel this does not give you.\n\
         - There is no bug bounty program.\n\n\
         ## Response timeline\n\n\
         - Acknowledgment: within {ACKNOWLEDGMENT_HOURS} hours of report\n\
         - Initial assessment: within {ASSESSMENT_DAYS} days (severity classification)\n\
         - Fix or mitigation: within 30 days for critical/high severity, 90 days for \
         medium, best-effort for low\n\
         - Public disclosure: after the fix is released, or after \
         {DISCLOSURE_DEADLINE_DAYS} days if no fix (coordinated disclosure)\n\n\
         ## Severity\n\n\
         | Severity | Examples | Timeline |\n\
         |---|---|---|\n"
    ));
    for severity in SEVERITIES {
        let timeline = match severity.fix_deadline_days() {
            Some(days) => format!("{days} days"),
            None => "Best-effort".to_string(),
        };
        out.push_str(&format!(
            "| {} | {} | {timeline} |\n",
            severity.label(),
            severity.examples()
        ));
    }
    out.push_str("\n## Process\n\n");
    for (index, step) in PROCESS.iter().enumerate() {
        out.push_str(&format!("{}. {step}\n", index + 1));
    }
    out.push_str(&format!(
        "\n## Safe harbor\n\n{SAFE_HARBOR}\n\n\
         A report is tracked privately while the fix is developed, and disclosed \
         publicly once the release carrying it is out. If ninety days pass with no \
         fix, it is disclosed anyway, with guidance on mitigating it. There is no \
         public issues board for security reports, and a vulnerability should not be \
         filed as an ordinary issue anywhere.\n"
    ));
    out.push_str(&super::threat::published_section());
    out.push_str(&format!("\n---\n\n{HEADER}\n"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ninety_day_step_is_the_one_the_policy_points_at() {
        assert!(
            PROCESS[4].contains("Public disclosure after release"),
            "the safe-harbor paragraph promises disclosure after the release and step \
             five is `{}`",
            PROCESS[4]
        );
        assert!(
            PROCESS[5].contains("90 days"),
            "the safe-harbor paragraph promises disclosure at ninety days and step six \
             is `{}`",
            PROCESS[5]
        );
        let generated = security_md(DOMAIN);
        assert!(
            generated.contains("If ninety days pass with no")
                && generated.contains("disclosed publicly once the release carrying it is out"),
            "the safe-harbor paragraph does not give both disclosure routes"
        );
    }

    #[test]
    fn the_published_file_promises_no_channel_that_does_not_exist() {
        let published = published().expect("SECURITY.md is missing from the checkout");
        assert!(
            !published.contains("PGP key for encrypted reports is published"),
            "the policy promises a key, and there is none in the tree"
        );
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .find(|dir| dir.join(".git").exists())
            .expect("a checkout");
        let mut keys = Vec::new();
        let mut seen = 0usize;
        fn walk(dir: &std::path::Path, keys: &mut Vec<std::path::PathBuf>, seen: &mut usize) {
            let entries = std::fs::read_dir(dir).unwrap_or_else(|err| {
                panic!(
                    "{} cannot be listed, so nothing here says whether a key is \
                     in the tree: {err}",
                    dir.display()
                )
            });
            for entry in entries {
                let entry = entry.unwrap_or_else(|err| {
                    panic!("an entry under {} cannot be read: {err}", dir.display())
                });
                let path = entry.path();
                *seen += 1;
                if path.is_dir() {
                    if path
                        .file_name()
                        .is_some_and(|n| n == "target" || n == ".git")
                    {
                        continue;
                    }
                    walk(&path, keys, seen);
                } else if path
                    .extension()
                    .is_some_and(|e| e == "asc" || e == "gpg" || e == "pgp")
                {
                    keys.push(path);
                }
            }
        }
        walk(root, &mut keys, &mut seen);
        assert!(
            seen > 200,
            "the walk saw {seen} entries under the checkout, so it is reading \
             nothing and would report no key in a tree it never opened"
        );
        assert!(
            keys.is_empty(),
            "a key is in the tree and the policy says none is published: {keys:?}"
        );
    }

    #[test]
    fn the_published_file_matches_the_constants() {
        let published = published().expect("SECURITY.md is missing from the checkout");
        let generated = security_md(DOMAIN);
        assert!(
            published.contains(generated.trim()),
            "SECURITY.md has drifted. Regenerate it:\n  \
             cargo test --lib regenerate_security_md -- --ignored"
        );
        assert!(
            published.trim_end().ends_with(HEADER),
            "the note saying the file is generated is gone"
        );
        assert!(
            !published.starts_with(HEADER),
            "the first thing a reporter reads is maintainer housekeeping"
        );
    }

    #[test]
    fn the_published_file_carries_every_threat_vector() {
        let published = published().expect("SECURITY.md is missing from the checkout");
        for vector in crate::security::threat::VECTORS {
            assert!(
                published.contains(vector.name),
                "{} is not published",
                vector.name
            );
            assert!(
                published.contains(vector.mitigation),
                "{}'s mitigation is not published",
                vector.name
            );
        }
    }

    #[test]
    #[ignore = "writes SECURITY.md; run deliberately after changing the constants"]
    fn regenerate_security_md() {
        let path = security_md_path().expect("run this from a checkout");
        let body = security_md(DOMAIN);
        std::fs::write(&path, format!("{}\n", body.trim())).unwrap();
    }

    #[test]
    fn the_four_severities_have_the_declared_timelines() {
        assert_eq!(Severity::Critical.fix_deadline_days(), Some(30));
        assert_eq!(Severity::High.fix_deadline_days(), Some(30));
        assert_eq!(Severity::Medium.fix_deadline_days(), Some(90));
        assert_eq!(Severity::Low.fix_deadline_days(), None);
    }

    #[test]
    fn severities_parse_and_round_trip() {
        for severity in SEVERITIES {
            assert_eq!(Severity::parse(severity.label()), Some(*severity));
            assert_eq!(
                Severity::parse(&severity.label().to_uppercase()),
                Some(*severity)
            );
            assert!(!severity.examples().is_empty());
        }
        assert_eq!(Severity::parse("catastrophic"), None);
    }

    #[test]
    fn severity_orders_from_most_to_least_serious() {
        assert!(Severity::Critical < Severity::High);
        assert!(Severity::High < Severity::Medium);
        assert!(Severity::Medium < Severity::Low);
    }

    #[test]
    fn the_headline_commitments_are_the_declared_numbers() {
        assert_eq!(ACKNOWLEDGMENT_HOURS, 48);
        assert_eq!(ASSESSMENT_DAYS, 7);
        assert_eq!(DISCLOSURE_DEADLINE_DAYS, 90);
        const { assert!(!BUG_BOUNTY) };
    }

    fn fresh(severity: Severity) -> Report {
        Report {
            id: "R-001".into(),
            severity: Some(severity),
            acknowledged_hours: None,
            assessed_days: None,
            fixed_days: None,
        }
    }

    #[test]
    fn a_report_answered_on_time_breaches_nothing() {
        let report = Report {
            acknowledged_hours: Some(12),
            assessed_days: Some(3),
            fixed_days: Some(20),
            ..fresh(Severity::Critical)
        };
        assert!(report.overdue(25).is_empty());
        assert!(
            report.overdue(200).is_empty(),
            "a fixed report never ages into a breach"
        );
    }

    #[test]
    fn an_unacknowledged_report_breaches_at_forty_eight_hours() {
        let report = fresh(Severity::Low);
        assert!(
            report.overdue(1).is_empty(),
            "24h is still inside the window"
        );
        assert!(report.overdue(3).contains(&Breach::Acknowledgment));
    }

    #[test]
    fn an_unclassified_report_breaches_after_seven_days() {
        let report = Report {
            acknowledged_hours: Some(2),
            ..fresh(Severity::Medium)
        };
        assert!(!report.overdue(7).contains(&Breach::Assessment));
        assert!(report.overdue(8).contains(&Breach::Assessment));
    }

    #[test]
    fn a_critical_fix_breaches_at_thirty_days_and_medium_at_ninety() {
        let critical = Report {
            acknowledged_hours: Some(2),
            assessed_days: Some(1),
            ..fresh(Severity::Critical)
        };
        assert!(critical.overdue(30).is_empty());
        assert!(critical.overdue(31).contains(&Breach::Fix {
            severity: Severity::Critical,
            days: 30
        }));

        let medium = Report {
            acknowledged_hours: Some(2),
            assessed_days: Some(1),
            ..fresh(Severity::Medium)
        };
        assert!(medium.overdue(60).is_empty());
        assert!(medium.overdue(91).contains(&Breach::Fix {
            severity: Severity::Medium,
            days: 90
        }));
    }

    #[test]
    fn a_low_severity_report_never_breaches_a_fix_deadline() {
        let low = Report {
            acknowledged_hours: Some(2),
            assessed_days: Some(1),
            ..fresh(Severity::Low)
        };
        assert!(
            !low.overdue(365)
                .iter()
                .any(|b| matches!(b, Breach::Fix { .. }))
        );
    }

    #[test]
    fn disclosure_comes_due_at_ninety_days_whatever_the_severity() {
        let low = Report {
            acknowledged_hours: Some(2),
            assessed_days: Some(1),
            ..fresh(Severity::Low)
        };
        assert!(!low.may_disclose(90));
        assert!(low.may_disclose(91));
        assert!(low.overdue(91).contains(&Breach::DisclosureDue));
    }

    #[test]
    fn a_released_fix_permits_disclosure_immediately() {
        let fixed = Report {
            fixed_days: Some(5),
            ..fresh(Severity::Critical)
        };
        assert!(fixed.may_disclose(5));
    }

    #[test]
    fn the_process_is_the_six_declared_steps() {
        assert_eq!(PROCESS.len(), 6);
        assert!(PROCESS[0].contains("security mailbox"));
        assert!(PROCESS[5].contains("90 days"));
    }

    #[test]
    fn the_safe_harbor_promises_not_to_pursue_a_good_faith_reporter() {
        assert!(SAFE_HARBOR.contains("will not pursue legal action"));
    }

    #[test]
    fn security_md_is_generated_from_the_same_constants_the_checks_use() {
        let md = security_md("freedomllm.example");
        assert!(md.contains("security@freedomllm.example"));
        assert!(md.contains("within 48 hours"));
        assert!(md.contains("within 7 days"));
        assert!(md.contains("after 90 days if no fix"));
        assert!(md.contains("| critical | Sandbox escape"));
        assert!(md.contains("| low |"));
        assert!(md.contains("Best-effort"));
        assert!(md.contains("AGPL v3.0"));
        assert!(md.contains(SAFE_HARBOR));
    }

    #[test]
    fn the_generated_policy_does_not_promise_a_bounty() {
        assert!(security_md("x.example").contains("no bug bounty program"));
    }
}

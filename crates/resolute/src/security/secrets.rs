use crate::sandbox::redaction::Redactor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    ScannedAtWrite,
    DerivedFromLog,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Surface {
    pub name: &'static str,
    pub coverage: Coverage,
    pub verification: &'static str,
}

impl Surface {
    pub fn derives_from_log(&self) -> bool {
        self.coverage == Coverage::DerivedFromLog
    }
}

pub static SURFACES: &[Surface] = &[
    Surface {
        name: "Event log (tool_result, user_msg, model_turn)",
        coverage: Coverage::ScannedAtWrite,
        verification: "Two-pass verify",
    },
    Surface {
        name: "Memory files (MEMORY.md, topic files)",
        coverage: Coverage::ScannedAtWrite,
        verification: "Redaction pipeline scans before write. If secret detected after \
                       redaction pass, write refused.",
    },
    Surface {
        name: "Stubs (boundary, ingestion, user payload, stale)",
        coverage: Coverage::DerivedFromLog,
        verification: "Log redaction covers stubs",
    },
    Surface {
        name: "Retrievals (Retrieve tool)",
        coverage: Coverage::DerivedFromLog,
        verification: "Log redaction covers retrievals",
    },
    Surface {
        name: "Sidecar blobs",
        coverage: Coverage::ScannedAtWrite,
        verification: "Two-pass verify",
    },
    Surface {
        name: "Telemetry export",
        coverage: Coverage::ScannedAtWrite,
        verification: "Provenance + secrets + PII + paths",
    },
    Surface {
        name: "CLI output",
        coverage: Coverage::ScannedAtWrite,
        verification: "The answer is redacted whole before it is drawn; streamed pieces are \
                       not shown.",
    },
    Surface {
        name: "Platform messages",
        coverage: Coverage::ScannedAtWrite,
        verification: "Redacted before sending to platform",
    },
];

pub fn surface(name: &str) -> Option<&'static Surface> {
    SURFACES.iter().find(|s| s.name == name)
}

pub const MEMORY_WRITE_REJECTED: &str = "Write rejected: secret detected. You must redact the secret from your input and call again.";

pub const DETECTION_LAYERS: usize = 2;

pub fn redact_chunk(redactor: &Redactor, chunk: &str) -> String {
    redactor.redact(chunk).0
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfiguredSecret {
    pub name: String,
    pub value: &'static str,
}

pub const SECRET_PLACEHOLDER: &str = "[REDACTED]";

pub fn configured_secrets(names: &[String]) -> Vec<ConfiguredSecret> {
    names
        .iter()
        .map(|name| ConfiguredSecret {
            name: name.clone(),
            value: SECRET_PLACEHOLDER,
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub path: String,
    pub line: usize,
    pub kind: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Audit {
    pub files_scanned: usize,
    pub lines_scanned: usize,
    pub findings: Vec<Finding>,
}

impl Audit {
    pub fn is_clean(&self) -> bool {
        self.findings.is_empty()
    }

    pub fn summary(&self) -> String {
        if self.files_scanned == 0 { return "Redaction audit: 0 files, 0 lines scanned. Nothing to scan; no clean verdict is available.".to_string(); }
        if self.is_clean() {
            return format!(
                "Redaction audit: {} files, {} lines scanned. No unredacted secrets found.",
                self.files_scanned, self.lines_scanned
            );
        }
        format!(
            "Redaction audit: {} files, {} lines scanned. {} unredacted secret(s) found.",
            self.files_scanned,
            self.lines_scanned,
            self.findings.len()
        )
    }
}

pub fn audit_text(redactor: &Redactor, path: &str, text: &str) -> Vec<Finding> {
    text.lines()
        .enumerate()
        .filter_map(|(index, line)| {
            redactor.survives(line).map(|kind| Finding {
                path: path.to_string(),
                line: index + 1,
                kind,
            })
        })
        .collect()
}

pub fn coverage_lines() -> Vec<String> {
    let derived: Vec<&str> = SURFACES
        .iter()
        .filter(|surface| surface.derives_from_log())
        .map(|surface| surface.name)
        .collect();
    let scanned = SURFACES.len() - derived.len();

    let mut lines = vec![format!(
        "Redaction coverage: {} of {} surfaces are scanned at write; {} derive \
         from the already-redacted log and are covered by it.",
        scanned,
        SURFACES.len(),
        derived.len()
    )];
    for name in derived {
        lines.push(format!("  covered by derivation: {name}"));
    }
    lines.push(
        "Run this periodically. The daemon will not: your logs are yours, and reading them \
         is not something it does uninvited."
            .to_string(),
    );
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redactor() -> Redactor {
        Redactor::new().with_known("OPENROUTER_API_KEY", "tk-or-v1-abcdef0123456789")
    }

    #[test]
    fn all_eight_surfaces_are_enumerated() {
        assert_eq!(SURFACES.len(), 8);
        for name in [
            "Event log (tool_result, user_msg, model_turn)",
            "Memory files (MEMORY.md, topic files)",
            "Stubs (boundary, ingestion, user payload, stale)",
            "Retrievals (Retrieve tool)",
            "Sidecar blobs",
            "Telemetry export",
            "CLI output",
            "Platform messages",
        ] {
            assert!(surface(name).is_some(), "{name}");
        }
    }

    #[test]
    fn exactly_the_two_derived_surfaces_derive_from_the_log() {
        let derived: Vec<&str> = SURFACES
            .iter()
            .filter(|s| s.derives_from_log())
            .map(|s| s.name)
            .collect();
        assert_eq!(derived.len(), 2);
        assert!(derived.iter().any(|n| n.starts_with("Stubs")));
        assert!(derived.iter().any(|n| n.starts_with("Retrievals")));
    }

    #[test]
    fn every_surface_states_how_it_is_verified() {
        for s in SURFACES {
            assert!(!s.verification.is_empty(), "{}", s.name);
        }
    }

    #[test]
    fn the_stated_invariants_hold() {
        assert_eq!(DETECTION_LAYERS, 2);
        assert!(MEMORY_WRITE_REJECTED.starts_with("Write rejected"));
    }

    #[test]
    fn a_secret_in_one_chunk_is_redacted_before_display() {
        let out = redact_chunk(&redactor(), "your key is tk-or-v1-abcdef0123456789 ok");
        assert!(!out.contains("tk-or-v1-abcdef0123456789"));
        assert!(out.contains("[REDACTED"));
    }

    #[test]
    fn a_chunk_with_no_secret_passes_through_unchanged() {
        let line = "The build succeeded in 12 seconds.";
        assert_eq!(redact_chunk(&redactor(), line), line);
    }

    #[test]
    fn configured_secrets_show_names_and_never_values() {
        let listed = configured_secrets(&["OPENROUTER_API_KEY".into(), "GITHUB_TOKEN".into()]);
        assert_eq!(listed.len(), 2);
        for entry in listed {
            assert_eq!(entry.value, SECRET_PLACEHOLDER);
            assert!(!entry.name.is_empty());
        }
    }

    #[test]
    fn the_audit_finds_an_unredacted_secret_and_names_its_line() {
        let text = "line one\nkey = tk-or-v1-abcdef0123456789\nline three";
        let findings = audit_text(&redactor(), "sessions/abc/events.jsonl", text);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].line, 2);
        assert_eq!(findings[0].path, "sessions/abc/events.jsonl");
    }

    #[test]
    fn a_finding_never_carries_the_secret_it_found() {
        let text = "key = tk-or-v1-abcdef0123456789";
        let findings = audit_text(&redactor(), "memory/MEMORY.md", text);
        assert_eq!(findings.len(), 1);
        assert!(!findings[0].kind.contains("tk-or-v1-abcdef0123456789"));
        assert!(!format!("{:?}", findings[0]).contains("tk-or-v1-abcdef0123456789"));
    }

    #[test]
    fn a_properly_redacted_log_audits_clean() {
        let redactor = redactor();
        let (redacted, _) = redactor.redact("key = tk-or-v1-abcdef0123456789");
        assert!(audit_text(&redactor, "events.jsonl", &redacted).is_empty());
    }

    #[test]
    fn the_audit_summary_says_what_was_scanned_either_way() {
        let clean = Audit {
            files_scanned: 12,
            lines_scanned: 4_000,
            findings: Vec::new(),
        };
        assert!(clean.is_clean());
        assert!(clean.summary().contains("No unredacted secrets found"));
        assert!(clean.summary().contains("12 files"));

        let dirty = Audit {
            files_scanned: 12,
            lines_scanned: 4_000,
            findings: vec![Finding {
                path: "x".into(),
                line: 1,
                kind: "api_key".into(),
            }],
        };
        assert!(!dirty.is_clean());
        assert!(dirty.summary().contains("1 unredacted secret(s) found"));
    }
}

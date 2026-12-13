use crate::storage::Layout;

pub const USAGE: &str = "usage: resolute audit --redaction";

pub struct Output {
    pub lines: Vec<String>,
    pub ok: bool,
}

pub fn run(layout: &Layout, args: &[&str]) -> Output {
    if args != ["--redaction"] {
        return Output {
            lines: vec![USAGE.to_string()],
            ok: false,
        };
    }

    let paths = crate::config::load::Paths::discover_under(layout.root(), layout.root());
    let redactor = match crate::config::load(&paths) {
        Ok(config) => {
            let base = crate::sandbox::redaction::Redactor::new().allow_from_config(&config);
            crate::sandbox::redaction::seed_from_config(base, &config)
        }
        Err(_) => return Output { ok: false, lines: vec!["Redaction audit unavailable: configuration could not be loaded. No files were scanned. Fix the configuration and run the audit again.".into()] },
    };

    let mut audit = crate::security::secrets::Audit::default();
    let paths = match targets(layout) {
        Ok(paths) => paths,
        Err(why) => return Output { ok: false, lines: vec![format!("Redaction audit incomplete: {why}. Fix access to the audit files and run it again.")] },
    };
    let mut unreadable = Vec::new();
    for path in paths {
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(_) => { unreadable.push(path); continue; }
        };
        audit.files_scanned += 1;
        audit.lines_scanned += text.lines().count();
        audit.findings.extend(crate::security::secrets::audit_text(
            &redactor,
            &path.display().to_string(),
            &text,
        ));
    }

    let mut lines = if unreadable.is_empty() { vec![audit.summary()] } else {
        vec![format!("Redaction audit incomplete: {} files and {} lines scanned; {} files could not be read. No clean verdict is available. Fix access or encoding and run it again.", audit.files_scanned, audit.lines_scanned, unreadable.len())]
    };
    for path in &unreadable { lines.push(format!("  Could not read {}", path.display())); }
    lines.extend(crate::security::secrets::coverage_lines());
    for finding in &audit.findings {
        lines.push(format!(
            "  {}:{} - {}",
            finding.path, finding.line, finding.kind
        ));
    }
    if !audit.is_clean() {
        lines.push(String::new());
        let in_a_log = |finding: &&crate::security::secrets::Finding| finding.path.ends_with("events.jsonl");
        if audit.findings.iter().any(|finding| in_a_log(&finding)) {
            lines.push(
                "A session log is append-only, so the lines found in one cannot be redacted \
                 after the fact - rotate the credentials they name."
                    .to_string(),
            );
        }
        if audit.findings.iter().any(|finding| !in_a_log(&finding)) {
            lines.push(
                "A memory file is yours to edit: take the credential out of it, and rotate it \
                 too, because a session may already have read it."
                    .to_string(),
            );
        }
    }
    Output {
        ok: audit.is_clean() && audit.files_scanned > 0 && unreadable.is_empty(),
        lines,
    }
}

fn targets(layout: &Layout) -> Result<Vec<std::path::PathBuf>, String> {
    let mut out = Vec::new();
    match std::fs::read_dir(layout.sessions()) {
        Ok(sessions) => for entry in sessions {
            let entry = entry.map_err(|err| {
                format!(
                    "an entry in {} could not be read ({err}), so the audit would not cover \
                     every session. Check that directory's permissions and run it again.",
                    layout.sessions().display()
                )
            })?;
            let events = entry.path().join("events.jsonl");
            match events.try_exists() {
                Ok(true) => out.push(events),
                Ok(false) => {},
                Err(_) => return Err(format!("{} could not be inspected", events.display())),
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
        Err(_) => return Err(format!("{} could not be read", layout.sessions().display())),
    }
    collect_markdown(&layout.memory(), &mut out)?;
    out.sort();
    Ok(out)
}

fn collect_markdown(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) -> Result<(), String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(format!("{} could not be read", dir.display())),
    };
    for entry in entries {
        let entry = entry.map_err(|_| format!("{} has an unreadable entry", dir.display()))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|_| format!("{} could not be inspected", path.display()))?;
        if kind.is_dir() { collect_markdown(&path, out)?; }
        else if path.extension().is_some_and(|e| e == "md") { out.push(path); }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rig(tag: &str) -> (std::path::PathBuf, Layout) {
        let dir = crate::storage::scratch::root().join(format!(
            "audit-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions/s_1")).unwrap();
        std::fs::create_dir_all(dir.join("memory")).unwrap();
        let layout = Layout::at(&dir);
        (dir, layout)
    }

    #[test]
    fn a_clean_tree_passes_and_says_what_it_scanned() {
        let (dir, layout) = rig("clean");
        std::fs::write(
            dir.join("sessions/s_1/events.jsonl"),
            "{\"type\":\"user_msg\",\"payload\":{\"content\":\"hello\"}}\n",
        )
        .unwrap();
        std::fs::write(dir.join("memory/MEMORY.md"), "# notes\nnothing secret\n").unwrap();

        let out = run(&layout, &["--redaction"]);
        assert!(out.ok, "{:?}", out.lines);
        assert!(out.lines[0].contains("No unredacted secrets found"));
        assert!(out.lines[0].contains("2 files"), "{}", out.lines[0]);

        let report = out.lines.join("\n");
        assert!(
            report.contains("Redaction coverage"),
            "the audit says nothing about what it covers:\n{report}"
        );
        assert!(
            report.contains("covered by derivation"),
            "the surfaces covered by derivation are not named:\n{report}"
        );
        assert!(
            report.contains("The daemon will not"),
            "the operator is not told this audit is theirs to run:\n{report}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_leaked_key_is_reported_by_file_and_line_and_never_quoted() {
        let (dir, layout) = rig("leak");
        std::fs::write(
            dir.join("sessions/s_1/events.jsonl"),
            "line one is fine\nsk-abcdefghijklmnopqrstuvwxyz012345\n",
        )
        .unwrap();

        let out = run(&layout, &["--redaction"]);
        assert!(!out.ok, "a leaked key must fail the audit");
        let report = out.lines.join("\n");
        assert!(report.contains("1 unredacted secret(s) found"), "{report}");
        assert!(report.contains(":2 - api_key"), "{report}");
        assert!(
            !report.contains("sk-abcdefghijklmnop"),
            "the audit printed the secret it found:\n{report}"
        );
        assert!(report.contains("rotate the credentials"), "{report}");
        assert!(!report.contains("yours to edit"), "a finding in a log was called editable:\n{report}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_key_in_a_memory_file_is_called_editable_and_not_append_only() {
        let (dir, layout) = rig("memoryleak");
        std::fs::write(dir.join("sessions/s_1/events.jsonl"), "line one is fine\n").unwrap();
        std::fs::write(dir.join("memory/MEMORY.md"), "# notes\nsk-abcdefghijklmnopqrstuvwxyz012345\n").unwrap();
        let out = run(&layout, &["--redaction"]);
        let report = out.lines.join("\n");
        assert!(!out.ok && report.contains("MEMORY.md:2 - api_key"), "the control failed: the planted key was not found:\n{report}");
        assert!(report.contains("yours to edit"), "a key in a memory file is not said to be removable:\n{report}");
        assert!(!report.contains("append-only"), "a memory file was called append-only:\n{report}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_flag_is_required() {
        let (dir, layout) = rig("flag");
        let out = run(&layout, &[]);
        assert!(!out.ok);
        assert!(out.lines[0].contains("--redaction"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

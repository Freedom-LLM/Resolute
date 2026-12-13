use std::path::{Path, PathBuf};

use super::Trust;
use super::manifest::SkillManifest;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Eligible {
    pub name: String,
    pub version: String,
    pub trust: Trust,
}

pub fn path(layout: &crate::storage::Layout, session_id: &str) -> PathBuf {
    layout.session(session_id).join("trigger-skills.json")
}

pub fn current(installed: &[SkillManifest], trust_of: impl Fn(&str) -> Trust) -> Vec<Eligible> {
    let mut out: Vec<Eligible> = installed
        .iter()
        .filter(|skill| !skill.triggers.paths.is_empty() && skill.model_invocable)
        .filter_map(|skill| {
            let trust = trust_of(&skill.name);
            trust.may_auto_load().then(|| Eligible {
                name: skill.name.clone(),
                version: skill.version.clone(),
                trust,
            })
        })
        .collect();
    out.sort();
    out
}

fn to_json(set: &[Eligible]) -> String {
    let rows: Vec<serde_json::Value> = set
        .iter()
        .map(|e| {
            serde_json::json!({
                "name": e.name,
                "version": e.version,
                "trust": e.trust.as_str(),
            })
        })
        .collect();
    serde_json::Value::Array(rows).to_string()
}

fn from_json(text: &str) -> Option<Vec<Eligible>> {
    let rows = serde_json::from_str::<serde_json::Value>(text).ok()?;
    rows.as_array()?
        .iter()
        .map(|row| {
            Some(Eligible {
                name: row.get("name")?.as_str()?.to_string(),
                version: row.get("version")?.as_str()?.to_string(),
                trust: Trust::parse(row.get("trust")?.as_str()?)?,
            })
        })
        .collect()
}

pub fn record(at: &Path, set: &[Eligible], policy: crate::storage::perms::Policy) -> Option<String> {
    if at.exists() {
        return None;
    }
    crate::storage::atomic::write_replace(
        at,
        to_json(set).as_bytes(),
        policy,
        crate::storage::perms::Class::Data,
    )
    .err()
    .map(|err| {
        format!(
            "The skills that can fire a file trigger could not be recorded at {} ({err}), so a \
             later change to them will not be noticed when this session is resumed.",
            at.display()
        )
    })
}

pub fn read(at: &Path) -> Option<Vec<Eligible>> {
    read_or_why(at).ok().flatten()
}

pub fn read_or_why(at: &Path) -> Result<Option<Vec<Eligible>>, String> {
    let text = match crate::storage::atomic::read_regular_text(at) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(format!(
                "The record of the skills that could fire a file trigger when this session \
                 started, {}, cannot be read ({err}), so whether they have changed since is not \
                 known.",
                at.display()
            ));
        }
    };
    from_json(&text).map(Some).ok_or_else(|| {
        format!(
            "The record of the skills that could fire a file trigger when this session started, \
             {}, does not read as that record, so whether they have changed since is not known.",
            at.display()
        )
    })
}

pub fn divergence(recorded: &[Eligible], current: &[Eligible]) -> Vec<String> {
    let mut lines = Vec::new();
    for was in recorded {
        match current.iter().find(|now| now.name == was.name) {
            None => lines.push(format!(
                "`{}` could fire a file trigger when this session started and cannot now.",
                was.name
            )),
            Some(now) if now.version != was.version => lines.push(format!(
                "`{}` was version {} when this session started and is {} now.",
                was.name, was.version, now.version
            )),
            Some(now) if now.trust != was.trust => lines.push(format!(
                "`{}` was {} when this session started and is {} now.",
                was.name,
                was.trust.as_str(),
                now.trust.as_str()
            )),
            Some(_) => {}
        }
    }
    for now in current {
        if !recorded.iter().any(|was| was.name == now.name) {
            lines.push(format!(
                "`{}` can fire a file trigger now and could not when this session started.",
                now.name
            ));
        }
    }
    lines
}

pub fn report(lines: &[String]) -> Option<String> {
    if lines.is_empty() {
        return None;
    }
    let mut out = String::from(
        "The skills that can fire a file trigger have changed since this session started, \
         so it no longer replays identically:",
    );
    for line in lines {
        out.push_str("\n  - ");
        out.push_str(line);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(name: &str, version: &str, globs: &[&str], model_invocable: bool) -> SkillManifest {
        let text = format!(
            "[skill]\nname = \"{name}\"\nversion = \"{version}\"\nsummary = \"Does {name}\"\n\
             when_to_use = \"Use for {name}.\"\nlicense = \"MIT\"\n\
             model_invocable = {model_invocable}\n\
             [triggers]\npaths = [{}]\n",
            globs
                .iter()
                .map(|g| format!("\"{g}\""))
                .collect::<Vec<_>>()
                .join(", ")
        );
        crate::skills::manifest::load(name, &text).expect("fixture manifest")
    }

    fn eligible(name: &str, version: &str, trust: Trust) -> Eligible {
        Eligible {
            name: name.to_string(),
            version: version.to_string(),
            trust,
        }
    }

    fn eligibility_scratch(tag: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "eligibility-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_record_that_could_not_be_written_says_so() {
        let dir = eligibility_scratch("refused");
        std::fs::write(dir.join("session"), "a file where the session directory goes").unwrap();
        let at = dir.join("session").join("trigger-skills.json");
        let said = record(&at, &[eligible("triggers", "1.0.0", Trust::Community)], crate::storage::perms::Policy::default());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            said.as_deref().is_some_and(|why| why.contains("could not be recorded")),
            "a starting set that was never written was reported as recorded: {said:?}"
        );
    }

    #[test]
    fn a_record_that_does_not_read_is_named_rather_than_taken_as_no_record() {
        let dir = eligibility_scratch("unread");
        let unreadable = dir.join("a-directory.json");
        std::fs::create_dir_all(&unreadable).unwrap();
        let torn = dir.join("torn.json");
        std::fs::write(
            &torn,
            r#"[{"name":"triggers","version":"1.0.0","trust":"community"},{"name":"half"}]"#,
        )
        .unwrap();
        let absent = read_or_why(&dir.join("never.json"));
        let from_unreadable = read_or_why(&unreadable);
        let from_torn = read_or_why(&torn);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(absent, Ok(None), "the control: no record is no record");
        assert!(from_unreadable.is_err(), "a record that could not be read was taken as none: {from_unreadable:?}");
        assert!(from_torn.is_err(), "a torn row was dropped and the rest taken as the record: {from_torn:?}");
    }

    #[test]
    fn only_skills_that_could_actually_fire_are_counted() {
        let installed = vec![
            skill("triggers", "1.0.0", &["**/*.rs"], true),
            skill("quiet", "1.0.0", &[], true),
            skill("not-for-the-model", "1.0.0", &["**/*.rs"], false),
            skill("stranger", "1.0.0", &["**/*.rs"], true),
        ];
        let set = current(&installed, |name| {
            if name == "stranger" {
                Trust::Unverified
            } else {
                Trust::Community
            }
        });
        assert_eq!(
            set,
            vec![eligible("triggers", "1.0.0", Trust::Community)],
            "a skill that could not fire must not be reported as a divergence later"
        );
    }

    #[test]
    fn an_unchanged_set_says_nothing() {
        let set = vec![eligible("a", "1.0.0", Trust::Community)];
        assert!(divergence(&set, &set).is_empty());
        assert_eq!(report(&divergence(&set, &set)), None);
    }

    #[test]
    fn every_way_the_set_can_move_is_named() {
        let before = vec![
            eligible("gone", "1.0.0", Trust::Community),
            eligible("bumped", "1.0.0", Trust::Community),
            eligible("promoted", "1.0.0", Trust::Community),
            eligible("steady", "1.0.0", Trust::Community),
        ];
        let after = vec![
            eligible("bumped", "2.0.0", Trust::Community),
            eligible("promoted", "1.0.0", Trust::CoreVerified),
            eligible("steady", "1.0.0", Trust::Community),
            eligible("arrived", "1.0.0", Trust::Community),
        ];
        let lines = divergence(&before, &after);
        assert_eq!(lines.len(), 4, "one line each, and nothing for `steady`");
        assert!(lines[0].contains("gone") && lines[0].contains("cannot now"));
        assert!(lines[1].contains("bumped") && lines[1].contains("2.0.0"));
        assert!(lines[2].contains("promoted") && lines[2].contains("core-verified"));
        assert!(lines[3].contains("arrived"));
        assert!(!lines.iter().any(|l| l.contains("steady")));

        let report = report(&lines).expect("a divergence report");
        assert!(report.contains("no longer replays identically"));
    }

    #[test]
    fn the_record_survives_a_round_trip_and_is_written_once() {
        let dir = crate::storage::scratch::root().join(format!(
            "eligibility-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let at = dir.join("trigger-skills.json");

        let start = vec![
            eligible("a", "1.0.0", Trust::CoreVerified),
            eligible("b", "2.1.0", Trust::Community),
        ];
        record(&at, &start, crate::storage::perms::Policy::default());
        assert_eq!(read(&at).as_deref(), Some(start.as_slice()));

        record(
            &at,
            &[eligible("c", "1.0.0", Trust::Community)],
            crate::storage::perms::Policy::default(),
        );
        assert_eq!(read(&at).as_deref(), Some(start.as_slice()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_or_damaged_record_reads_as_absent_rather_than_empty() {
        let dir = crate::storage::scratch::root().join(format!(
            "eligibility-bad-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let at = dir.join("trigger-skills.json");

        assert_eq!(read(&at), None, "no file at all");
        std::fs::write(&at, "{ not json").unwrap();
        assert_eq!(read(&at), None, "a damaged file");
        std::fs::write(&at, "[]").unwrap();
        assert_eq!(read(&at), Some(Vec::new()), "an empty set is an answer");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn trigger_skill_records_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"[]", |path| {
            assert_eq!(read_or_why(path)?, Some(Vec::new()));
            Ok(())
        });
    }
}

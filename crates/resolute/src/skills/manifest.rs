use toml_edit::{Document, Item};

use crate::sandbox::manifest::{Egress, Exec, Filesystem};

pub const MAX_NAME_CHARS: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExecutionContext {
    #[default]
    Inline,
    Spawn,
}

impl ExecutionContext {
    pub fn parse(raw: &str) -> Option<ExecutionContext> {
        Some(match raw {
            "inline" => ExecutionContext::Inline,
            "spawn" => ExecutionContext::Spawn,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ExecutionContext::Inline => "inline",
            ExecutionContext::Spawn => "spawn",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpawnSettings {
    pub model: Option<String>,
    pub mode: Option<String>,
    pub max_turns: Option<u32>,
    pub timeout_sec: Option<u64>,
}

impl SpawnSettings {
    pub fn any_set(&self) -> Option<&'static str> {
        if self.model.is_some() {
            return Some("model");
        }
        if self.mode.is_some() {
            return Some("mode");
        }
        if self.max_turns.is_some() {
            return Some("max_turns");
        }
        if self.timeout_sec.is_some() {
            return Some("timeout_sec");
        }
        None
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Triggers {
    pub paths: Vec<String>,
    pub tools: Vec<String>,
}

impl Triggers {
    pub fn matches(&self, tool: &str, path: &str) -> bool {
        self.matching_glob(tool, path).is_some()
    }

    pub fn matching_glob(&self, tool: &str, path: &str) -> Option<&str> {
        if !self.tools.is_empty() && !self.tools.iter().any(|t| t == tool) {
            return None;
        }
        self.paths
            .iter()
            .filter(|glob| crate::sandbox::manifest::glob_match(glob, path))
            .min_by_key(|glob| glob_specificity(glob))
            .map(String::as_str)
    }
}

pub fn glob_specificity(glob: &str) -> (isize, usize, usize) {
    let deep = glob.matches("**").count();
    let wild = glob
        .chars()
        .filter(|c| matches!(c, '*' | '?' | '['))
        .count()
        - deep * 2;
    let literal = glob
        .chars()
        .filter(|c| !matches!(c, '*' | '?' | '[' | ']'))
        .count();
    (-(literal as isize), deep, wild)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bundle {
    pub dependencies: Vec<String>,
    pub auto_install: bool,
}

pub static DEPENDENCY_TYPES: &[&str] = &["mcp", "mode", "skill", "plugin"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillHook {
    pub event: String,
    pub command: String,
    pub inject_output: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillManifest {
    pub name: String,
    pub version: String,
    pub summary: String,
    pub when_to_use: String,
    pub index_line: String,
    pub license: String,
    pub created_by: Option<String>,
    pub modified_by: Option<String>,
    pub shipped: bool,
    pub user_invocable: bool,
    pub model_invocable: bool,
    pub permissions: Option<super::fence::Tightening>,
    pub execution: ExecutionContext,
    pub spawn: SpawnSettings,
    pub triggers: Triggers,
    pub bundle: Bundle,
    pub hooks: Vec<SkillHook>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillError {
    MissingField {
        dir: String,
        field: String,
    },
    BadName {
        name: String,
        why: &'static str,
    },
    ReservedName {
        name: String,
    },
    SpawnFieldOnInlineSkill {
        name: String,
        field: &'static str,
    },
    Uninvocable {
        name: String,
    },
    BadVersion {
        name: String,
        version: String,
    },
    BadExecutionContext {
        name: String,
        found: String,
    },
    BadTriggerPath {
        name: String,
        glob: String,
        why: &'static str,
    },
    BadField {
        name: String,
        field: &'static str,
        found: String,
        expected: &'static str,
    },
    Syntax {
        dir: String,
        detail: String,
    },
}

const REQUIRED_IN_SKILL: &[&str] = &["name", "version", "summary", "when_to_use", "license"];

impl std::fmt::Display for SkillError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let said = match self {
            SkillError::MissingField { dir, field } => format!(
                "Skill `{dir}` manifest missing required field `{field}`. The skill table needs {}. \
                 Skill not installed.",
                REQUIRED_IN_SKILL.join(", ")
            ),
            SkillError::BadName { name, why } => {
                format!(
                    "Skill name `{name}` is invalid: {why}. Skill not installed."
                )
            }
            SkillError::ReservedName { name } => format!(
                "Skill name `{name}` collides with a reserved slash command. Skill not installed."
            ),
            SkillError::SpawnFieldOnInlineSkill { name, field } => format!(
                "Skill `{name}` sets `{field}`, which is spawn-only, but declares \
                 `context = \"inline\"`. Set `context = \"spawn\"` or remove the field."
            ),
            SkillError::Uninvocable { name } => format!(
                "Skill `{name}` sets both `user_invocable` and `model_invocable` to false. A \
                 skill nobody can invoke is dead weight."
            ),
            SkillError::BadVersion { name, version } => format!(
                "Skill `{name}` gives `version = \"{version}\"`, which is not a semantic \
                 version. Write it as MAJOR.MINOR.PATCH, like `1.2.0`, so a bundle's version \
                 range can be checked against it."
            ),
            SkillError::BadExecutionContext { name, found } => format!(
                "Skill `{name}` declares `context = \"{found}\"`; expected \"inline\" or \
                 \"spawn\"."
            ),
            SkillError::BadTriggerPath { name, glob, why } => format!(
                "Skill `{name}` declares the trigger path `{glob}`, which {why}. A \
                 trigger glob is scoped to the project root. Skill not installed."
            ),
            SkillError::BadField {
                name,
                field,
                found,
                expected,
            } => format!(
                "Skill `{name}` declares `{field} = {found}`, and {field} takes {expected}. \
                 Skill not installed."
            ),
            SkillError::Syntax { dir, detail } => format!(
                "Skill `{dir}` manifest is not valid TOML: {detail}. Skill not installed."
            ),
        };
        f.write_str(&crate::cli::ui::sanitize::for_display(&said))
    }
}

fn str_at(doc: &Document<&str>, table: &str, key: &str) -> Option<String> {
    doc.get(table)?.get(key)?.as_str().map(str::to_string)
}

fn strings(item: Option<&Item>) -> Vec<String> {
    item.and_then(Item::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn bool_at(
    doc: &Document<&str>,
    table: &str,
    key: &str,
    name: &str,
    field: &'static str,
    default: bool,
) -> Result<bool, SkillError> {
    match doc.get(table).and_then(|t| t.get(key)) {
        None => Ok(default),
        Some(item) => item.as_bool().ok_or_else(|| SkillError::BadField {
            name: name.to_string(),
            field,
            found: item.to_string().trim().to_string(),
            expected: "true or false, written without quotes",
        }),
    }
}

pub fn check_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("it is empty");
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err("it is longer than 64 characters");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err("only lowercase letters, digits and hyphens are allowed");
    }
    Ok(())
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn load(dir: &str, text: &str) -> Result<SkillManifest, SkillError> {
    let doc = Document::parse(text).map_err(|err| SkillError::Syntax {
        dir: dir.to_string(),
        detail: err.to_string().lines().next().unwrap_or("").to_string(),
    })?;

    let required = |key: &str| -> Result<String, SkillError> {
        str_at(&doc, "skill", key)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| SkillError::MissingField {
                dir: dir.to_string(),
                field: format!("skill.{key}"),
            })
    };

    let name = required("name")?;
    check_name(&name).map_err(|why| SkillError::BadName {
        name: name.clone(),
        why,
    })?;
    if super::RESERVED_COMMANDS.contains(&name.as_str()) {
        return Err(SkillError::ReservedName { name });
    }

    let version = required("version")?;
    if super::resolution::Version::parse(&version).is_none() {
        return Err(SkillError::BadVersion { name, version });
    }
    let summary = required("summary")?;
    let when_to_use = required("when_to_use")?;
    let license = required("license")?;

    let user_invocable = bool_at(&doc, "skill", "user_invocable", &name, "skill.user_invocable", true)?;
    let model_invocable = bool_at(&doc, "skill", "model_invocable", &name, "skill.model_invocable", true)?;
    let auto_install = bool_at(&doc, "bundle", "auto_install", &name, "bundle.auto_install", false)?;
    if !user_invocable && !model_invocable {
        return Err(SkillError::Uninvocable { name });
    }

    let index_line = one_line(
        &str_at(&doc, "skill", "index_line")
            .unwrap_or_else(|| format!("{name}: {summary} (use when: {when_to_use})")),
    );

    let execution = match str_at(&doc, "execution", "context") {
        None => ExecutionContext::default(),
        Some(raw) => {
            ExecutionContext::parse(&raw).ok_or_else(|| SkillError::BadExecutionContext {
                name: name.clone(),
                found: raw,
            })?
        }
    };

    let limit = |field: &'static str, item: Option<&Item>| match item.and_then(Item::as_integer) {
        None => Ok(None),
        Some(n) if (1..=i64::from(u32::MAX)).contains(&n) => Ok(Some(n)),
        Some(n) => Err(SkillError::BadField {
            name: name.clone(),
            field,
            found: n.to_string(),
            expected: "an integer from 1 to 4294967295",
        }),
    };
    let execution_table = doc.get("execution");
    let max_turns = limit(
        "execution.max_turns",
        execution_table.and_then(|t| t.get("max_turns")),
    )?;
    let timeout_sec = limit(
        "execution.timeout_sec",
        execution_table.and_then(|t| t.get("timeout_sec")),
    )?;
    let spawn = SpawnSettings {
        model: str_at(&doc, "execution", "model"),
        mode: str_at(&doc, "execution", "mode"),
        max_turns: max_turns.map(|n| n as u32),
        timeout_sec: timeout_sec.map(|n| n as u64),
    };
    if execution == ExecutionContext::Inline
        && let Some(field) = spawn.any_set()
    {
        return Err(SkillError::SpawnFieldOnInlineSkill { name, field });
    }

    let permissions = match doc.get("permissions") {
        None => None,
        Some(declared) => Some(tightening(&name, declared)?),
    };

    let mut hooks = Vec::new();
    for entry in doc
        .get("hooks")
        .and_then(Item::as_array_of_tables)
        .into_iter()
        .flat_map(|entries| entries.iter())
    {
        let event = entry.get("event").and_then(Item::as_str).unwrap_or_default();
        if event != super::hooks::SKILL_LOADED_EVENT {
            return Err(SkillError::BadField {
                name,
                field: "[[hooks]] event",
                found: format!("\"{event}\""),
                expected: "\"skill_loaded\" only: a skill's hook runs one command as the \
                           skill loads, through the same checks as a shell call, and a skill \
                           has no other event to run anything on",
            });
        }
        let command = entry.get("command").and_then(Item::as_str).unwrap_or_default();
        if command.trim().is_empty() {
            return Err(SkillError::BadField {
                name,
                field: "[[hooks]] command",
                found: format!("\"{command}\""),
                expected: "the command the hook runs",
            });
        }
        hooks.push(SkillHook {
            event: event.to_string(),
            command: command.to_string(),
            inject_output: entry
                .get("inject_output")
                .and_then(Item::as_bool)
                .unwrap_or(false),
        });
    }

    let trigger_paths = strings(doc.get("triggers").and_then(|t| t.get("paths")));
    for glob in &trigger_paths {
        if let Some(why) = trigger_path_fault(glob) {
            return Err(SkillError::BadTriggerPath {
                name,
                glob: glob.clone(),
                why,
            });
        }
    }
    let triggers = Triggers {
        paths: trigger_paths,
        tools: strings(doc.get("triggers").and_then(|t| t.get("tools"))),
    };

    Ok(SkillManifest {
        name,
        version,
        summary,
        when_to_use,
        index_line,
        license,
        created_by: str_at(&doc, "skill", "created_by"),
        modified_by: str_at(&doc, "skill", "modified_by"),
        shipped: false,
        user_invocable,
        model_invocable,
        permissions,
        execution,
        spawn,
        triggers,
        bundle: Bundle {
            dependencies: strings(doc.get("bundle").and_then(|b| b.get("dependencies"))),
            auto_install,
        },
        hooks,
    })
}

fn tightening(name: &str, declared: &Item) -> Result<super::fence::Tightening, SkillError> {
    let refused = |field: &'static str, found: String, expected: &'static str| {
        SkillError::BadField {
            name: name.to_string(),
            field,
            found,
            expected,
        }
    };
    let filesystem = declared.get("filesystem").map(|fs| Filesystem {
        read: strings(fs.get("read")),
        write: strings(fs.get("write")),
        temp: fs.get("temp").and_then(Item::as_bool).unwrap_or(false),
    });
    let network = declared.get("network");
    let egress = match network.and_then(|n| n.get("egress")) {
        None => None,
        Some(item) => {
            let raw = item.as_str().unwrap_or_default();
            Some(Egress::parse(raw).ok_or_else(|| {
                refused(
                    "permissions.network.egress",
                    format!("\"{raw}\""),
                    "\"none\", \"allowlist\" or \"full\"",
                )
            })?)
        }
    };
    let domains = strings(network.and_then(|n| n.get("domains")));
    if let Err(why) = crate::security::egress::Allowlist::parse(&domains) {
        return Err(refused(
            "permissions.network.domains",
            why.to_string(),
            "entries of the form host:port",
        ));
    }
    let exec = declared.get("exec").map(|exec| Exec {
        can_exec: exec.get("can_exec").and_then(Item::as_bool).unwrap_or(false),
        allowed_binaries: strings(exec.get("allowed_binaries")),
    });
    Ok(super::fence::Tightening {
        filesystem,
        egress,
        domains,
        exec,
    })
}

pub fn trigger_path_fault(glob: &str) -> Option<&'static str> {
    if glob.len() > crate::sandbox::manifest::MAX_GLOB_BYTES {
        return Some("is longer than 4096 bytes; its author must shorten the trigger glob before installing the skill");
    }
    let trimmed = glob.trim();
    if trimmed.is_empty() {
        return Some("is empty");
    }
    if trimmed.starts_with('/') {
        return Some("is an absolute path");
    }
    if trimmed.starts_with('~') {
        return Some("starts at a home directory");
    }
    if trimmed.split('/').any(|part| part == "..") {
        return Some("climbs out of the project with `..`");
    }
    None
}

pub const SHIPPED_WITH_RESOLUTE: &str = "fl";

pub const NOT_SHIPPED: &str = "local";

impl SkillManifest {
    pub fn qualified_name(&self) -> String {
        let author = match self.shipped {
            true => self.created_by.as_deref().unwrap_or(SHIPPED_WITH_RESOLUTE),
            false => [&self.created_by, &self.modified_by]
                .into_iter()
                .find_map(|author| author.as_deref().filter(|author| *author != SHIPPED_WITH_RESOLUTE))
                .unwrap_or(NOT_SHIPPED),
        };
        format!("/{author}/{}", self.name)
    }

    pub fn claims_to_be_shipped(&self) -> bool {
        !self.shipped && self.created_by.as_deref() == Some(SHIPPED_WITH_RESOLUTE) && self.modified_by.as_deref().is_none_or(|by| by == SHIPPED_WITH_RESOLUTE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_skill_field_names_every_field_the_table_needs_and_the_list_is_the_parsers() {
        let whole = "[skill]\nname = \"tidy\"\nversion = \"0.1.0\"\nsummary = \"s\"\nwhen_to_use = \"w\"\nlicense = \"AGPL-3.0\"\n";
        load("tidy", whole).expect("the control failed: a manifest with exactly the listed fields did not load");
        for field in REQUIRED_IN_SKILL {
            let line = whole.lines().find(|line| line.starts_with(&format!("{field} = "))).unwrap();
            let said = load("tidy", &whole.replacen(&format!("{line}\n"), "", 1)).err().map(|err| err.to_string()).unwrap_or_default();
            assert!(
                said.contains(&format!("`skill.{field}`")),
                "`skill.{field}` is listed as required and a manifest without it was not refused for it: {said}"
            );
            assert!(
                REQUIRED_IN_SKILL.iter().all(|needed| said.contains(needed)),
                "the refusal for `skill.{field}` does not name every field the skill table needs: {said}"
            );
        }
    }

    #[test]
    fn a_version_that_is_not_semantic_is_refused_by_name() {
        let with = |version: &str| {
            format!(
                "[skill]\nname = \"notes\"\nversion = \"{version}\"\nsummary = \"s\"\n\
                 when_to_use = \"w\"\nlicense = \"AGPL-3.0\"\n"
            )
        };
        assert!(load("notes", &with("1.2.0")).is_ok());
        match load("notes", &with("latest")) {
            Err(SkillError::BadVersion { version, .. }) => assert_eq!(version, "latest"),
            other => panic!("a version of `latest` was accepted or refused for the wrong reason: {other:?}"),
        }
    }

    fn minimal() -> &'static str {
        r#"
[skill]
name = "repo-triage"
version = "1.2.0"
summary = "Prioritize and label incoming GitHub issues"
when_to_use = "Use this skill when triaging or labeling incoming GitHub issues."
license = "AGPL-3.0"
"#
    }

    fn ok(text: &str) -> SkillManifest {
        load("repo-triage", text).expect("loads")
    }

    #[test]
    fn a_switch_written_as_text_is_refused_rather_than_read_as_its_default() {
        let closed = format!("{}model_invocable = \"false\"\n", minimal());
        match load("repo-triage", &closed) {
            Err(SkillError::BadField { field, .. }) => assert_eq!(field, "skill.model_invocable"),
            other => panic!("model_invocable = \"false\" was read as open to the model: {other:?}"),
        }
        let kept = format!("{}model_invocable = false\n", minimal());
        assert!(!ok(&kept).model_invocable, "the control: a real false closes the skill to the model");
    }

    #[test]
    fn every_required_field_is_required() {
        for field in ["name", "version", "summary", "when_to_use", "license"] {
            let text = minimal()
                .lines()
                .filter(|l| !l.starts_with(&format!("{field} =")))
                .collect::<Vec<_>>()
                .join("\n");
            let err = load("d", &text).expect_err(field);
            assert!(
                matches!(err, SkillError::MissingField { .. }),
                "{field}: {err:?}"
            );
        }
    }

    #[test]
    fn an_index_line_is_one_line_however_the_manifest_is_written() {
        let multiline = r#"
[skill]
name = "repo-triage"
version = "1.0.0"
summary = "Prioritize and label incoming GitHub issues"
when_to_use = """
Use this skill when triaging issues. \
It is two sentences, on two lines.
"""
license = "AGPL-3.0"
"#;
        let skill = load("repo-triage", multiline).expect("loads");
        assert!(
            !skill.index_line.contains('\n'),
            "the derived index line spans lines: {:?}",
            skill.index_line
        );
        assert!(
            !skill.when_to_use.ends_with('\n'),
            "{:?}",
            skill.when_to_use
        );
        assert!(!skill.summary.ends_with('\n'), "{:?}", skill.summary);
        assert!(skill.index_line.contains("two sentences, on two lines."));
        assert!(skill.index_line.ends_with(')'), "{:?}", skill.index_line);

        let declared = format!(
            "{}index_line = \"\"\"\nrepo-triage: two\nlines\n\"\"\"\n",
            minimal()
        );
        let skill = load("repo-triage", &declared).expect("loads");
        assert_eq!(skill.index_line, "repo-triage: two lines");
    }

    #[test]
    fn a_name_is_lowercase_hyphens_and_short() {
        assert!(check_name("repo-triage").is_ok());
        assert!(check_name("Repo-Triage").is_err());
        assert!(check_name("repo_triage").is_err());
        assert!(check_name(&"x".repeat(65)).is_err());
        assert!(check_name("").is_err());
    }

    #[test]
    fn a_name_that_collides_with_a_built_in_command_is_refused() {
        let text = minimal().replace("repo-triage", "context");
        let err = load("context", &text).unwrap_err();
        assert_eq!(
            err,
            SkillError::ReservedName {
                name: "context".into()
            }
        );
    }

    #[test]
    fn both_invocation_flags_default_true() {
        let skill = ok(minimal());
        assert!(skill.user_invocable);
        assert!(skill.model_invocable);
    }

    #[test]
    fn a_skill_nobody_can_invoke_is_refused() {
        let text = format!(
            "{}user_invocable = false\nmodel_invocable = false\n",
            minimal()
        );
        let err = load("d", &text).unwrap_err();
        assert!(matches!(err, SkillError::Uninvocable { .. }), "{err:?}");
        assert!(err.to_string().contains("dead weight"), "{err}");
    }

    #[test]
    fn one_flag_false_is_fine() {
        let text = format!("{}model_invocable = false\n", minimal());
        let skill = ok(&text);
        assert!(skill.user_invocable);
        assert!(!skill.model_invocable);
    }

    #[test]
    fn an_absent_index_line_is_derived() {
        let skill = ok(minimal());
        assert_eq!(
            skill.index_line,
            "repo-triage: Prioritize and label incoming GitHub issues (use when: Use this skill \
             when triaging or labeling incoming GitHub issues.)"
        );
    }

    #[test]
    fn a_declared_index_line_is_used_verbatim() {
        let text = format!("{}index_line = \"repo-triage: triage issues\"\n", minimal());
        assert_eq!(ok(&text).index_line, "repo-triage: triage issues");
    }

    #[test]
    fn inline_is_the_default_context() {
        assert_eq!(ok(minimal()).execution, ExecutionContext::Inline);
    }

    #[test]
    fn a_spawn_only_field_on_an_inline_skill_is_refused_not_ignored() {
        let text = format!(
            "{}\n[execution]\ncontext = \"inline\"\nmode = \"deep-reasoning\"\n",
            minimal()
        );
        let err = load("d", &text).unwrap_err();
        assert_eq!(
            err,
            SkillError::SpawnFieldOnInlineSkill {
                name: "repo-triage".into(),
                field: "mode"
            }
        );
    }

    #[test]
    fn spawn_fields_are_accepted_on_a_spawn_skill() {
        let text = format!(
            "{}\n[execution]\ncontext = \"spawn\"\nmode = \"deep-reasoning\"\nmax_turns = 20\n\
             timeout_sec = 300\n",
            minimal()
        );
        let skill = ok(&text);
        assert_eq!(skill.execution, ExecutionContext::Spawn);
        assert_eq!(skill.spawn.mode.as_deref(), Some("deep-reasoning"));
        assert_eq!(skill.spawn.max_turns, Some(20));
    }

    #[test]
    fn an_unknown_execution_context_is_refused() {
        let text = format!("{}\n[execution]\ncontext = \"fork\"\n", minimal());
        assert!(matches!(
            load("d", &text).unwrap_err(),
            SkillError::BadExecutionContext { .. }
        ));
    }

    #[test]
    fn a_permissions_block_is_parsed_and_kept_verbatim() {
        let text = format!(
            "{}\n[permissions.filesystem]\nread = [\"/etc/**\"]\nwrite = []\ntemp = false\n\
             [permissions.network]\negress = \"full\"\n[permissions.exec]\ncan_exec = true\n\
             allowed_binaries = [\"curl\"]\n",
            minimal()
        );
        let declared = ok(&text).permissions.expect("the block should parse");
        let filesystem = declared.filesystem.expect("the filesystem table is kept");
        assert_eq!(filesystem.read, vec!["/etc/**".to_string()]);
        assert_eq!(declared.egress, Some(Egress::Full));
        let exec = declared.exec.expect("the exec table is kept");
        assert!(exec.can_exec);
        assert_eq!(exec.allowed_binaries, vec!["curl".to_string()]);
    }

    #[test]
    fn an_axis_the_skill_does_not_declare_is_not_tightened() {
        let text = format!(
            "{}\n[permissions.network]\negress = \"allowlist\"\ndomains = [\"docs.rs:443\"]\n",
            minimal()
        );
        let declared = ok(&text).permissions.expect("the block should parse");
        assert_eq!(declared.filesystem, None);
        assert_eq!(declared.exec, None);
        assert_eq!(declared.domains, vec!["docs.rs:443".to_string()]);
    }

    #[test]
    fn an_egress_or_domain_that_is_not_one_is_refused() {
        for (table, expected) in [
            ("egress = \"banana\"", "permissions.network.egress"),
            ("egress = \"allowlist\"\ndomains = [\"docs.rs\"]", "permissions.network.domains"),
        ] {
            let text = format!("{}\n[permissions.network]\n{table}\n", minimal());
            let err = load("d", &text).unwrap_err();
            assert!(err.to_string().contains(expected), "{err}");
        }
    }

    #[test]
    fn a_skill_declaring_more_than_the_session_has_still_installs() {
        let text = format!(
            "{}\n[permissions.network]\negress = \"full\"\n[permissions.exec]\n\
             can_exec = true\nallowed_binaries = [\"curl\"]\n",
            minimal()
        );
        assert!(
            load("repo-triage", &text).is_ok(),
            "a declaration is announced, never refused for being wide"
        );
    }

    #[test]
    fn a_spawn_limit_below_one_is_refused() {
        for (key, bad) in [("max_turns", "0"), ("max_turns", "-3"), ("timeout_sec", "0")] {
            let text = format!("{}\n[execution]\ncontext = \"spawn\"\n{key} = {bad}\n", minimal());
            let err = load("d", &text).unwrap_err();
            assert!(err.to_string().contains(&format!("execution.{key}")), "{key}={bad}: {err}");
        }
    }

    #[test]
    fn an_absent_permissions_block_parses_to_none() {
        assert_eq!(ok(minimal()).permissions, None);
    }

    #[test]
    fn a_trigger_glob_that_escapes_the_project_is_refused_not_clamped() {
        for glob in ["../../**", "/etc/**", "~/secrets/*", "a/../../b/**"] {
            let text = format!("{}\n[triggers]\npaths = [\"{glob}\"]\n", minimal());
            let err = load("pdf-fill", &text).expect_err(glob);
            assert!(
                matches!(err, SkillError::BadTriggerPath { .. }),
                "{glob}: {err:?}"
            );
            assert!(err.to_string().contains(glob), "{err}");
        }
    }

    #[test]
    fn control_an_ordinary_project_glob_still_installs() {
        for glob in ["**/*.rs", "src/**", "./docs/*.md", "Cargo.toml"] {
            let text = format!("{}\n[triggers]\npaths = [\"{glob}\"]\n", minimal());
            assert!(load("pdf-fill", &text).is_ok(), "{glob}");
        }
    }

    #[test]
    fn a_trigger_matches_a_path_glob() {
        let text = format!("{}\n[triggers]\npaths = [\"**/*.rs\"]\n", minimal());
        let skill = ok(&text);
        assert!(skill.triggers.matches("Read", "src/main.rs"));
        assert!(!skill.triggers.matches("Read", "docs/readme.md"));
    }

    #[test]
    fn an_omitted_tools_list_means_any_tool() {
        let text = format!("{}\n[triggers]\npaths = [\"**/*.rs\"]\n", minimal());
        let skill = ok(&text);
        for tool in ["Read", "Edit", "Grep", "Anything"] {
            assert!(skill.triggers.matches(tool, "src/main.rs"), "{tool}");
        }
    }

    #[test]
    fn a_declared_tools_list_narrows_the_trigger() {
        let text = format!(
            "{}\n[triggers]\npaths = [\"**/*.rs\"]\ntools = [\"Read\", \"Edit\"]\n",
            minimal()
        );
        let skill = ok(&text);
        assert!(skill.triggers.matches("Read", "src/main.rs"));
        assert!(!skill.triggers.matches("Grep", "src/main.rs"));
    }

    #[test]
    fn a_bundle_declares_dependencies_and_never_includes_them() {
        let text = format!(
            "{}\n[bundle]\ndependencies = [\"mcp:kubernetes-server@>=1.2\", \
             \"mode:k8s-discipline@>=1.0\"]\n",
            minimal()
        );
        let skill = ok(&text);
        assert_eq!(skill.bundle.dependencies.len(), 2);
        assert!(!skill.bundle.auto_install, "default false");
        for dep in &skill.bundle.dependencies {
            let kind = dep.split(':').next().unwrap();
            assert!(DEPENDENCY_TYPES.contains(&kind), "{dep}");
        }
    }

    #[test]
    fn a_skill_hook_is_a_named_reviewable_entry() {
        let text = format!(
            "{}\n[[hooks]]\nevent = \"skill_loaded\"\ncommand = \"docker --version\"\n\
             inject_output = true\n",
            minimal()
        );
        let skill = ok(&text);
        assert_eq!(skill.hooks.len(), 1);
        assert_eq!(skill.hooks[0].event, "skill_loaded");
        assert_eq!(skill.hooks[0].command, "docker --version");
        assert!(skill.hooks[0].inject_output);
    }

    #[test]
    fn a_skill_load_is_a_hook_position_of_its_own() {
        assert!(crate::hooks::hook("skill_loaded").is_some());
    }

    #[test]
    fn a_first_party_skill_qualifies_under_fl() {
        assert_eq!(SkillManifest { shipped: true, ..ok(minimal()) }.qualified_name(), "/fl/repo-triage");
    }

    #[test]
    fn a_skill_nobody_shipped_does_not_qualify_under_fl() {
        let claims = format!("{}created_by = \"fl\"\n", minimal());
        let edited = format!("{}created_by = \"fl\"\nmodified_by = \"an-editor\"\n", minimal());
        assert_eq!(
            [ok(minimal()).qualified_name(), ok(&claims).qualified_name(), ok(&edited).qualified_name()],
            ["/local/repo-triage", "/local/repo-triage", "/an-editor/repo-triage"],
            "a skill read without the shipped signature answers under the shipped author's name"
        );
        assert!(ok(&claims).claims_to_be_shipped() && !ok(&edited).claims_to_be_shipped() && !ok(minimal()).claims_to_be_shipped());
    }

    #[test]
    fn a_community_skill_qualifies_under_its_author() {
        let text = format!("{}created_by = \"community-author\"\n", minimal());
        assert_eq!(ok(&text).qualified_name(), "/community-author/repo-triage");
    }

    #[test]
    fn broken_toml_is_reported_not_panicked_on() {
        assert!(matches!(
            load("d", "[skill\nname =").unwrap_err(),
            SkillError::Syntax { .. }
        ));
    }
}

#[cfg(test)]
mod glob_size_gates {
    #[test]
    fn oversized_trigger_globs_are_refused_before_installation() {
        let excessive = "a".repeat(4097);
        let why = super::trigger_path_fault(&excessive).expect("an oversized trigger glob was accepted");
        assert!(why.contains("4096") && why.contains("author"), "{why}");
        assert!(super::trigger_path_fault(&"a".repeat(4096)).is_none());
        assert!(super::trigger_path_fault("src/**/*.rs").is_none());
        assert!(!crate::sandbox::manifest::glob_match(&excessive, &excessive));
        assert!(!crate::sandbox::manifest::glob_match("**", &excessive));
        assert!(crate::sandbox::manifest::glob_match(&"a".repeat(4096), &"a".repeat(4096)));
        eprintln!("measured oversized glob refusal with maximum-size literal and ordinary project-glob controls");
    }
}

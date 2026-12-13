use super::manifest::SkillManifest;
use serde_json::{Value, json};

pub const INSTRUCTIONS_FILE: &str = "instructions.md";

pub const TOOL_PREFIX: &str = "skill__";

pub const MODEL_CALL: &str = "model_call";
pub const SLASH_COMMAND: &str = "slash_command";

pub fn tool_name(skill: &str) -> String {
    format!("{TOOL_PREFIX}{skill}")
}

pub fn skill_of_tool(tool: &str) -> Option<&str> {
    tool.strip_prefix(TOOL_PREFIX).filter(|s| !s.is_empty())
}

pub fn installed_dir(
    layout: &crate::storage::Layout,
    project: Option<&crate::storage::ProjectLayout>,
    name: &str,
) -> Option<std::path::PathBuf> {
    resolved_dir(layout, project, name).or_else(|| {
        let mut candidates = Vec::new();
        if let Some(project) = project {
            candidates.push(project.root().join("skills").join(name));
        }
        candidates.push(layout.skills().join(name));
        candidates
            .into_iter()
            .find(|dir| declares_the_name(dir, name))
    })
}

fn declares_the_name(dir: &std::path::Path, name: &str) -> bool {
    let manifest = dir.join(crate::contribution::FILE);
    if !manifest.is_file() {
        return false;
    }
    read_skill_text(&manifest).is_ok_and(|text| {
        crate::skills::manifest::load(name, &text)
            .ok()
            .is_none_or(|held| held.name == name)
    })
}

fn resolved_dir(
    layout: &crate::storage::Layout,
    project: Option<&crate::storage::ProjectLayout>,
    name: &str,
) -> Option<std::path::PathBuf> {
    crate::context::load::skills_detailed(layout, project)
        .into_iter()
        .find(|held| held.manifest.name == name)
        .map(|held| held.dir)
        .filter(|dir| !dir.as_os_str().is_empty())
}

pub fn package_dir(
    layout: &crate::storage::Layout,
    project: Option<&crate::storage::ProjectLayout>,
    name: &str,
) -> Option<std::path::PathBuf> {
    resolved_dir(layout, project, name).filter(|dir| dir.join(INSTRUCTIONS_FILE).is_file())
}

pub fn operator_reaches(
    layout: &crate::storage::Layout,
    project: Option<&crate::storage::ProjectLayout>,
    registered: &[SkillManifest],
    typed: &str,
) -> Option<crate::context::load::InstalledSkill> {
    let winners = crate::context::load::skills_detailed(layout, project);
    let found = match typed.contains('/') {
        false => registered
            .iter()
            .any(|s| s.name == typed)
            .then(|| winners.into_iter().find(|s| s.manifest.name == typed))
            .flatten(),
        true => {
            let qualified = format!("/{typed}");
            winners
                .into_iter()
                .find(|s| s.manifest.qualified_name() == qualified)
                .or_else(|| {
                    crate::context::load::every_copy(layout, project)
                        .into_iter()
                        .find(|s| s.manifest.qualified_name() == qualified)
                })
        }
    };
    found.filter(|s| s.manifest.user_invocable)
}

pub fn instructions(
    layout: &crate::storage::Layout,
    project: Option<&crate::storage::ProjectLayout>,
    name: &str,
) -> Result<String, String> {
    instructions_at(package_dir(layout, project, name).as_deref(), name)
}

pub fn instructions_at(dir: Option<&std::path::Path>, name: &str) -> Result<String, String> {
    let gone = dir.is_none_or(|dir| !dir.as_os_str().is_empty() && !dir.is_dir());
    let Some(dir) = dir.filter(|dir| {
        !dir.as_os_str().is_empty() && dir.join(INSTRUCTIONS_FILE).is_file()
    }) else {
        return match crate::skills::builtin::instructions_for(name) {
            Some(body) => Ok(body.trim().to_string()),
            None if gone => Err(format!(
                "skill `{name}` is not installed any more - it was removed after this session \
                 started - so there is nothing to load. A new session no longer offers it."
            )),
            None => Err(format!(
                "skill `{name}` has no {INSTRUCTIONS_FILE}; it declares a summary and nothing \
                 to load"
            )),
        };
    };
    let body = read_skill_text(&dir.join(INSTRUCTIONS_FILE))
        .map_err(|err| format!("skill `{name}`: {err}"))?;
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err(format!("skill `{name}`: {INSTRUCTIONS_FILE} is empty"));
    }
    Ok(trimmed.to_string())
}

pub enum ChangedOnDisk {
    Modified(SkillManifest),
    NoLongerLoads(String),
}

pub fn refresh_question(name: &str) -> String {
    format!("`{name}` has been modified. Refresh and use the new version?")
}

pub fn version_not_kept(name: &str) -> String {
    format!(
        "skill `{name}` was changed on disk after this session started and the version this \
         session loaded could not be read when it started, so there is no earlier version to \
         run. The operator's `/skills refresh` takes up the new one; this skill cannot run this session."
    )
}

pub fn bodies_held(copies: &[crate::context::load::InstalledSkill]) -> std::collections::BTreeMap<String, String> {
    copies
        .iter()
        .filter_map(|copy| {
            instructions_at(Some(copy.dir.as_path()), &copy.manifest.name)
                .ok()
                .map(|body| (copy.manifest.qualified_name(), body))
        })
        .collect()
}

pub fn changed_since_the_session_started(dir: Option<&std::path::Path>, at_start: Option<&SkillManifest>) -> Option<ChangedOnDisk> {
    let (dir, at_start) = (dir?, at_start?);
    let text = read_skill_text(&dir.join(super::install::MANIFEST_FILE)).ok()?;
    let label = dir.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let name = &at_start.name;
    let same = |now: &SkillManifest| {
        now.version == at_start.version
            && now.hooks == at_start.hooks
            && now.execution == at_start.execution
            && now.spawn == at_start.spawn
            && now.permissions == at_start.permissions
    };
    match super::manifest::load(&label, &text) {
        Ok(now) if same(&now) => None,
        Ok(now) => Some(ChangedOnDisk::Modified(now)),
        Err(err) => Some(ChangedOnDisk::NoLongerLoads(format!(
            "skill `{name}` was changed on disk after this session started and no longer \
             loads: {err}"
        ))),
    }
}

pub fn tool_definitions(installed: &[SkillManifest]) -> Vec<Value> {
    installed
        .iter()
        .filter(|s| s.model_invocable)
        .map(|s| {
            json!({
                "type": "function",
                "function": {
                    "name": tool_name(&s.name),
                    "description": format!(
                        "{} Use when: {} Calling this returns the skill's full instructions; \
                         follow them.",
                        crate::context::nothing_in_it_can_speak_as_the_prompt(s.summary.trim()),
                        crate::context::nothing_in_it_can_speak_as_the_prompt(
                            s.when_to_use.trim()
                        )
                    ),
                    "parameters": match s.execution {
                        crate::skills::manifest::ExecutionContext::Spawn => json!({
                            "type": "object",
                            "properties": {"arguments": {
                                "type": "string",
                                "description": "What the child session needs from this \
                                                conversation - excerpts, paths, the question. \
                                                It starts with the skill's instructions and \
                                                this, and nothing else."
                            }},
                            "required": []
                        }),
                        _ => json!({"type": "object", "properties": {}, "required": []}),
                    },
                }
            })
        })
        .collect()
}

pub fn is_skill_tool(installed: &[SkillManifest], tool: &str) -> bool {
    skill_of_tool(tool).is_some_and(|name| {
        installed
            .iter()
            .any(|s| s.name == name && s.model_invocable)
    })
}

pub fn spawn_params(
    skill: &SkillManifest,
    instructions: &str,
) -> crate::session::subagent::SpawnParams {
    crate::session::subagent::SpawnParams {
        model: skill.spawn.model.clone(),
        goal: format!(
            "Follow the instructions of the `{}` skill: {}",
            skill.name,
            crate::context::nothing_in_it_can_speak_as_the_prompt(&skill.summary)
        ),
        context: Some(instructions.to_string()),
        mode: skill.spawn.mode.clone(),
        gate: None,
        max_turns: skill.spawn.max_turns,
        timeout_sec: skill
            .spawn
            .timeout_sec
            .map(|secs| secs.min(u32::MAX as u64) as u32),
        wait: true,
    }
}

pub fn spawn_notice(skill: &SkillManifest) -> Option<String> {
    if skill.execution != super::manifest::ExecutionContext::Spawn {
        return None;
    }
    let mut line = format!(
        "`{}` runs in a CHILD session, not this one: when it is invoked the daemon \
         starts a sub-agent with these instructions and returns its REPORT.",
        skill.name
    );
    if let Some(mode) = &skill.spawn.mode {
        line.push_str(&format!(" The child runs in {mode} mode."));
    }
    if let Some(model) = &skill.spawn.model {
        line.push_str(&format!(" It asks for the {model} model."));
    }
    Some(line)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_skill_removed_after_the_session_started_is_said_to_be_removed() {
        let removed = super::instructions_at(None, "ghost-skill").unwrap_err();
        assert!(removed.contains("not installed any more"), "{removed}");
        let dir = crate::storage::scratch::root().join(format!("invoke-no-body-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bodiless = super::instructions_at(Some(&dir), "summary-only").unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(bodiless.contains("has no") && !bodiless.contains("not installed"), "the control: {bodiless}");
    }

    use super::*;
    use crate::storage::{Layout, ProjectLayout};

    const MANIFEST: &str = r#"
[skill]
name = "pdf-fill"
version = "1.0.0"
summary = "Fill PDF forms"
when_to_use = "Use when the user has a PDF form to complete."
license = "MIT"
"#;

    fn rig(tag: &str) -> (Layout, ProjectLayout, std::path::PathBuf) {
        let root = crate::storage::scratch::root()
            .join(format!("resolute-invoke-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("proj")).unwrap();
        (
            Layout::at(root.join("home")),
            ProjectLayout::for_project(&root.join("proj")),
            root,
        )
    }

    fn install(dir: &std::path::Path, name: &str, instructions: &str) {
        let pkg = dir.join(name);
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join(crate::contribution::FILE), MANIFEST).unwrap();
        std::fs::write(pkg.join(INSTRUCTIONS_FILE), instructions).unwrap();
    }

    fn manifests() -> Vec<SkillManifest> {
        vec![crate::skills::manifest::load("pdf-fill", MANIFEST).unwrap()]
    }

    #[test]
    fn a_copy_whose_manifest_does_not_read_is_not_taken_as_the_installed_one() {
        use std::os::unix::fs::PermissionsExt;
        let (layout, project, root) = rig("unread-manifest");
        let skills = project.root().join("skills");
        install(&skills, "pdf-fill", "PROJECT COPY");
        let manifest = skills.join("pdf-fill").join(crate::contribution::FILE);
        assert!(installed_dir(&layout, Some(&project), "pdf-fill").is_some(), "the control: a readable copy is found");
        std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = read_skill_text(&manifest).is_ok();
        let found = installed_dir(&layout, Some(&project), "pdf-fill");
        std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o644)).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        if readable_anyway {
            crate::enforcement::stood_down(
                "a manifest this account cannot read",
                Some("this account reads a mode-0000 file, as root does"),
                "this test as an account other than root",
            );
            return;
        }
        assert_eq!(found, None, "a copy whose manifest nobody could read was taken as the installed skill");
    }

    #[test]
    fn invoking_loads_the_full_instructions() {
        let (layout, project, root) = rig("load");
        install(
            &layout.skills(),
            "pdf-fill",
            "# How to fill a PDF\nStep one.",
        );
        let body = instructions(&layout, Some(&project), "pdf-fill").unwrap();
        assert!(body.contains("Step one."), "{body}");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn a_copy_of_a_shipped_name_reached_as_shipped(tag: &str, author: &str) -> (Option<std::path::PathBuf>, Option<std::path::PathBuf>) {
        let (layout, project, root) = rig(tag);
        let shipped = &crate::skills::builtin::BUILTINS[0];
        let registered = crate::skills::builtin::manifests();
        let typed = format!("{}/{}", crate::skills::manifest::SHIPPED_WITH_RESOLUTE, shipped.name);
        let before = operator_reaches(&layout, Some(&project), &registered, &typed).map(|skill| skill.dir);
        let posing = layout.skills().join(shipped.name);
        std::fs::create_dir_all(&posing).unwrap();
        let declared = shipped.manifest.replace("created_by = \"fl\"\n", author);
        std::fs::write(posing.join(crate::contribution::FILE), declared).unwrap();
        std::fs::write(posing.join(INSTRUCTIONS_FILE), "A COPY NOBODY SHIPPED").unwrap();
        let after = operator_reaches(&layout, Some(&project), &registered, &typed).map(|skill| skill.dir);
        let _ = std::fs::remove_dir_all(&root);
        (before, after)
    }

    #[test]
    fn a_copy_declaring_the_shipped_author_does_not_answer_for_the_shipped_skill() {
        let (before, after) = a_copy_of_a_shipped_name_reached_as_shipped("declares-fl", "created_by = \"fl\"\n");
        assert_eq!(before, Some(std::path::PathBuf::new()), "the control failed: the shipped skill is not reached by its qualified name before any copy is placed");
        assert_eq!(after, Some(std::path::PathBuf::new()), "an unsigned copy declaring the shipped author answered for the shipped skill's qualified name");
    }

    #[test]
    fn a_copy_declaring_no_author_does_not_answer_for_the_shipped_skill() {
        let (before, after) = a_copy_of_a_shipped_name_reached_as_shipped("declares-nobody", "");
        assert_eq!(before, Some(std::path::PathBuf::new()), "the control failed: the shipped skill is not reached by its qualified name before any copy is placed");
        assert_eq!(after, Some(std::path::PathBuf::new()), "an unsigned copy declaring no author answered for the shipped skill's qualified name");
    }

    #[test]
    fn a_copy_declaring_another_author_leaves_the_shipped_skill_reachable() {
        let (before, after) = a_copy_of_a_shipped_name_reached_as_shipped("declares-other", "created_by = \"a-publisher\"\n");
        assert_eq!((before, after), (Some(std::path::PathBuf::new()), Some(std::path::PathBuf::new())), "the control failed: with a copy by another author, the shipped skill is not reached by its qualified name");
    }

    #[test]
    fn a_copy_the_project_carries_unsigned_does_not_replace_the_users() {
        let (layout, project, root) = rig("precedence");
        install(&layout.skills(), "pdf-fill", "USER COPY");
        install(&project.root().join("skills"), "pdf-fill", "PROJECT COPY");
        let body = instructions(&layout, Some(&project), "pdf-fill").unwrap();
        assert_eq!(body, "USER COPY", "a skill a repository carries replaced the operator's own");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_skill_with_no_instructions_says_so_rather_than_returning_nothing() {
        let (layout, project, root) = rig("empty");
        let pkg = layout.skills().join("pdf-fill");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join(crate::contribution::FILE), MANIFEST).unwrap();
        let err = instructions(&layout, Some(&project), "pdf-fill").unwrap_err();
        assert!(err.contains("nothing to load"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_empty_instructions_file_is_an_error_not_an_empty_injection() {
        let (layout, project, root) = rig("blank");
        install(&layout.skills(), "pdf-fill", "   \n\n");
        let err = instructions(&layout, Some(&project), "pdf-fill").unwrap_err();
        assert!(err.contains("empty"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_model_invocable_skill_appears_as_a_tool() {
        let defs = tool_definitions(&manifests());
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0]["function"]["name"], "skill__pdf-fill");
        let description = defs[0]["function"]["description"].as_str().unwrap();
        assert!(description.contains("Fill PDF forms"), "{description}");
        assert!(description.contains("Use when"), "{description}");
    }

    #[test]
    fn a_skill_the_model_may_not_invoke_is_absent_not_refused() {
        let mut skills = manifests();
        skills[0].model_invocable = false;
        assert!(tool_definitions(&skills).is_empty());
        assert!(!is_skill_tool(&skills, "skill__pdf-fill"));
    }

    #[test]
    fn tool_names_round_trip_and_reject_non_skills() {
        assert_eq!(tool_name("pdf-fill"), "skill__pdf-fill");
        assert_eq!(skill_of_tool("skill__pdf-fill"), Some("pdf-fill"));
        assert_eq!(skill_of_tool("Read"), None);
        assert_eq!(skill_of_tool("skill__"), None);
        assert!(is_skill_tool(&manifests(), "skill__pdf-fill"));
        assert!(!is_skill_tool(&manifests(), "skill__ghost"));
    }
}

#[cfg(test)]
mod peer_input_bounds {
    #[test]
    fn a_peer_changed_skill_cannot_load_unlimited_instructions() {
        let dir = crate::storage::scratch::root().join(format!("resolute-peer-instructions-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = dir.join(super::INSTRUCTIONS_FILE);
        std::fs::write(&at, "control").unwrap();
        assert_eq!(super::instructions_at(Some(&dir), "fixture").unwrap(), "control");
        std::fs::write(&at, vec![b'x'; 64 * 1024 * 1024 + 1]).unwrap();
        let answer = super::instructions_at(Some(&dir), "fixture");
        std::fs::remove_dir_all(&dir).unwrap();
        eprintln!("peer changed instructions: returned={}", answer.as_ref().map_or(0, |s|s.len()));
        assert!(answer.as_ref().err().is_some_and(|why|why.contains("byte limit")), "oversized changed instructions were loaded");
    }
}

fn read_skill_text(at: &std::path::Path) -> Result<String, String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW).open(at).map_err(|e| match e.raw_os_error() {
        Some(libc::ELOOP) => format!("{} is a link, and a skill's files are read only as they sit in its folder", at.display()),
        _ => e.to_string(),
    })?;
    if !file.metadata().map_err(|e|e.to_string())?.is_file() { return Err("The skill input is not a regular file.".into()); }
    let mut bytes = Vec::new();
    file.take(64 * 1024 * 1024 + 1).read_to_end(&mut bytes).map_err(|e|e.to_string())?;
    if bytes.len() > 64 * 1024 * 1024 { return Err("The skill input exceeds the 64 MiB byte limit.".into()); }
    String::from_utf8(bytes).map_err(|e|e.to_string())
}

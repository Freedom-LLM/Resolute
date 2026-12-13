use serde_json::{Value, json};

use crate::context::load::InstalledSkill;
use crate::storage::Layout;

pub fn installed_skills(layout: &Layout) -> Value {
    let trust_of = super::install::trust_resolver(layout, None);
    let rows: Vec<Value> = crate::context::load::skills_detailed(layout, None)
        .iter()
        .map(|skill| skill_row(skill, trust_of(&skill.manifest.name)))
        .collect();
    json!({
        "skills": rows,
        "not_loaded": crate::context::load::skill_faults(layout, None),
        "directory": layout.skills().display().to_string(),
    })
}

pub fn skill_row(skill: &InstalledSkill, trust: super::Trust) -> Value {
    let manifest = &skill.manifest;
    let shipped = skill.dir.as_os_str().is_empty();
    let used_by: Vec<&str> = [
        manifest.user_invocable.then_some("you"),
        manifest.model_invocable.then_some("the agent"),
    ]
    .into_iter()
    .flatten()
    .collect();
    json!({
        "name": manifest.name,
        "version": manifest.version,
        "description": manifest.summary.trim(),
        "when_to_use": manifest.when_to_use.trim(),
        "tier": trust.as_str(),
        "shipped": shipped,
        "lives": if shipped { Value::Null } else { json!(skill.dir.display().to_string()) },
        "used_by": used_by,
        "notes": super::triggers::status_lines(manifest, trust),
    })
}

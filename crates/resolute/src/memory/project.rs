use crate::projects::identity::ProjectId;
use crate::storage::Layout;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(crate) const JOURNAL: &str = "project-memory-migration.json";

fn a_journal_refusal(path: &Path, why: impl std::fmt::Display) -> String {
    format!(
        "Project memory at {} is unavailable ({why}). The operator repairs or restores the matching memory and project registry before retrying; no memory is assigned to another project.",
        path.display()
    )
}

pub(super) fn migrate(layout: &Layout) -> Result<(), String> {
    let projects = crate::projects::identity::memory_owners(layout.root())?;
    migrate_held(layout, &projects)
}

pub(crate) fn capture_held(
    layout: &Layout,
    projects: &[(ProjectId, PathBuf, bool)],
) -> Result<(), String> {
    captured(layout, projects).map(|_| ())
}

fn captured(
    layout: &Layout,
    projects: &[(ProjectId, PathBuf, bool)],
) -> Result<Option<(crate::storage::lock::Guard, Value)>, String> {
    if !layout.root().exists() {
        return Ok(None);
    }
    let path = layout.root().join(JOURNAL);
    let lock = crate::storage::lock::exclusive(&path);
    if !lock.was_taken() {
        return Err(a_journal_refusal(&path, "its migration lock could not be taken"));
    }
    let previous = match crate::storage::atomic::read_regular_text(&path) {
        Ok(text) => Some(serde_json::from_str::<Value>(&text).map_err(|why| a_journal_refusal(&path, why))?),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => None,
        Err(why) => return Err(a_journal_refusal(&path, why)),
    };
    let initial = previous.is_none();
    let before = previous.clone();
    let mut journal = previous.unwrap_or_else(|| json!({"version":1,"sources":{},"paths":{}}));
    if journal["version"] != 1 || !journal["sources"].is_object() || !journal["paths"].is_object() {
        return Err(a_journal_refusal(&path, "unsupported ownership record"));
    }
    for (folder, owner) in journal["paths"].as_object().unwrap() {
        if !Path::new(folder).is_absolute()
            || !owner.is_null()
                && owner
                    .as_str()
                    .and_then(|raw| ProjectId::id_named(raw).ok())
                    .is_none()
        {
            return Err(a_journal_refusal(&path, "invalid saved legacy folder or owner"));
        }
    }
    let mut eligible = std::collections::BTreeMap::<String, Vec<&ProjectId>>::new();
    for (id, folder, still_own) in projects {
        if !folder.is_absolute() {
            return Err(a_journal_refusal(&path, format!("the held folder {} is not absolute", folder.display())));
        }
        let candidates = eligible.entry(folder.display().to_string()).or_default();
        if *still_own {
            candidates.push(id);
        }
    }
    for (folder, candidates) in eligible {
        journal["paths"].as_object_mut().unwrap().entry(folder).or_insert_with(|| {
            if initial && candidates.len() == 1 {
                json!(candidates[0].id_text())
            } else {
                Value::Null
            }
        });
    }
    match std::fs::symlink_metadata(layout.memory()) {
        Ok(meta) if !meta.is_dir() || meta.file_type().is_symlink() => {
            return Err(a_journal_refusal(
                &layout.memory(),
                "the memory root is not a real directory",
            ));
        }
        Err(why) if why.kind() != std::io::ErrorKind::NotFound => {
            return Err(a_journal_refusal(&layout.memory(), why));
        }
        _ => {}
    }
    let paths = journal["paths"].clone();
    let sources = journal["sources"].as_object_mut().unwrap();
    for (source, owner) in sources.iter() {
        if Path::new(source).components().count() != 1
            || !matches!(
                Path::new(source).components().next(),
                Some(std::path::Component::Normal(_))
            )
            || matches!(
                source.as_str(),
                super::SHARED_PARTITION | "_projects" | "_unavailable"
            )
            || source.starts_with(super::AGENT_PARTITION_PREFIX)
        {
            return Err(a_journal_refusal(&path, "invalid legacy memory source"));
        }
        if !owner.is_null() {
            let id = owner
                .as_str()
                .and_then(|raw| ProjectId::id_named(raw).ok())
                .ok_or_else(|| a_journal_refusal(&path, "invalid saved project id"))?;
            if !projects.iter().any(|(held, _, _)| held == &id) {
                return Err(a_journal_refusal(
                    &path,
                    "a saved owner is missing from the project registry",
                ));
            }
        }
    }
    for (_, folder, _) in projects {
        let key = super::legacy_project_path_key(&folder.display().to_string());
        let source = layout.memory().join(&key);
        let present_at_capture = initial && match std::fs::symlink_metadata(&source) {
            Ok(_) => true,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => false,
            Err(why) => return Err(a_journal_refusal(&source, why)),
        };
        sources.entry(key).or_insert_with(|| {
            if present_at_capture {
                paths[folder.display().to_string()].clone()
            } else {
                Value::Null
            }
        });
    }
    match std::fs::read_dir(layout.memory()) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|why| a_journal_refusal(&path, why))?;
                let key = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| a_journal_refusal(&entry.path(), "non-UTF-8 memory entry"))?;
                if matches!(
                    key.as_str(),
                    super::SHARED_PARTITION | "_projects" | "_unavailable"
                ) || key.starts_with(super::AGENT_PARTITION_PREFIX)
                {
                    continue;
                }
                sources.entry(key).or_insert(Value::Null);
            }
        }
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
        Err(why) => return Err(a_journal_refusal(&layout.memory(), why)),
    }
    if before.as_ref() != Some(&journal) {
        crate::storage::atomic::write_replace(
            &path,
            journal.to_string().as_bytes(),
            Default::default(),
            crate::storage::perms::Class::Data,
        )
        .map_err(|why| a_journal_refusal(&path, why))?;
    }
    Ok(Some((lock, journal)))
}

fn migrate_held(
    layout: &Layout,
    projects: &[(ProjectId, PathBuf, bool)],
) -> Result<(), String> {
    let Some((_held, journal)) = captured(layout, projects)? else {
        return Ok(());
    };
    for (source, owner) in journal["sources"].as_object().unwrap() {
        let Some(owner) = owner.as_str() else {
            let source = layout.memory().join(source);
            if source.try_exists().map_err(|why| a_journal_refusal(&source, why))? {
                crate::output::tell_whoever_acted(&a_journal_refusal(&source, "no unique original owner is held; preserve this shelf and restore its matching ownership record while Resolute is stopped").to_string());
            }
            continue;
        };
        let source = layout.memory().join(source);
        let meta = match std::fs::symlink_metadata(&source) {
            Ok(meta) => meta,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => continue,
            Err(why) => return Err(a_journal_refusal(&source, why)),
        };
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(a_journal_refusal(
                &source,
                "the legacy partition is not a real directory",
            ));
        }
        let parent = layout.memory().join("_projects");
        if std::fs::symlink_metadata(&parent)
            .is_ok_and(|meta| !meta.is_dir() || meta.file_type().is_symlink())
        {
            return Err(a_journal_refusal(
                &parent,
                "the project namespace is not a real directory",
            ));
        }
        std::fs::create_dir_all(&parent).map_err(|why| a_journal_refusal(&parent, why))?;
        crate::storage::perms::tighten_directory(&parent).map_err(|why| a_journal_refusal(&parent, why))?;
        let target = parent.join(owner);
        match std::fs::symlink_metadata(&target) {
            Ok(_) => {
                return Err(a_journal_refusal(
                    &target,
                    "both legacy and id-keyed partitions exist; preserve both and reconcile them while Resolute is stopped",
                ));
            }
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
            Err(why) => return Err(a_journal_refusal(&target, why)),
        }
        std::fs::rename(&source, &target).map_err(|why| a_journal_refusal(&source, why))?;
    }
    Ok(())
}

pub(super) fn key(layout: &Layout, folder: &str) -> Result<Option<String>, String> {
    migrate(layout)?;
    if folder.is_empty() {
        return Ok(None);
    }
    Ok(
        crate::projects::identity::project_held_at(layout.root(), Path::new(folder))?
            .filter(|(_, status)| *status != crate::projects::identity::Status::Removed)
            .map(|(id, _)| format!("_projects/{id}")),
    )
}

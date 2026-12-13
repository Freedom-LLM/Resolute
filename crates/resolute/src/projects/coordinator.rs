use super::identity::{ProjectId, Status};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::Path;

pub const COORDINATORS_FILE: &str = "coordinators.json";

fn repair(data_root: &Path, why: impl std::fmt::Display) -> String {
    format!(
        "{} is not a usable coordinator record ({why}). The operator repairs or restores it while Resolute is stopped; coordinator access is unavailable until then. Do not retry. No coordinator was reassigned.",
        data_root.join(COORDINATORS_FILE).display()
    )
}

fn project_required(root: &Path) -> String {
    format!("{} is not a current project folder, so no coordinator was assigned. The operator opens its listed folder or makes this folder a project with New project on the Projects page before assigning a coordinator.", root.display())
}

fn read(data_root: &Path) -> Result<Map<String, Value>, String> {
    match super::a_list_it_can_read(&data_root.join(COORDINATORS_FILE))? {
        None => Ok(Map::new()),
        Some(Value::Object(held)) => Ok(held),
        Some(_) => Err(repair(data_root, "it is not an object")),
    }
}

fn write(data_root: &Path, held: &Map<String, Value>) -> Result<(), String> {
    crate::storage::atomic::write_replace(
        &data_root.join(COORDINATORS_FILE),
        Value::Object(held.clone()).to_string().as_bytes(),
        crate::storage::perms::Policy::configured_for_operator(),
        crate::storage::perms::Class::Data,
    )
    .map_err(|why| repair(data_root, why))
}

fn unowned_notice(data_root: &Path, key: &str) -> Option<String> {
    static REPORTED: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeSet<(std::path::PathBuf, String)>>> = std::sync::OnceLock::new();
    let mut reported = REPORTED.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if !reported.insert((data_root.to_path_buf(), key.to_string())) { return None; }
    Some(format!("{} contains an unassigned legacy coordinator row {key}. The operator keeps a copy of that row, then removes that exact key from {} while Resolute is stopped if it is no longer needed. To retain the row, the operator restores its matching project list and ownership journal from the same backup before starting Resolute. No coordinator was reassigned.", data_root.join(COORDINATORS_FILE).display(), data_root.join(COORDINATORS_FILE).display()))
}

fn migrate_locked(
    data_root: &Path,
    owners: &BTreeMap<String, Option<ProjectId>>,
) -> Result<Map<String, Value>, String> {
    let before = read(data_root)?;
    let mut held = before.clone();
    for (key, session) in &before {
        if session.as_str().is_none() {
            return Err(repair(data_root, "a session id is not a string"));
        }
        if !Path::new(key).is_absolute() {
            ProjectId::id_named(key).map_err(|why| repair(data_root, why))?;
            continue;
        }
        let Some(Some(id)) = owners.get(key) else {
            if let Some(said) = unowned_notice(data_root, key) { crate::output::tell_whoever_acted(&said.to_string()); }
            continue;
        };
        if held
            .get(id.id_text())
            .is_some_and(|current| current != session)
        {
            return Err(repair(
                data_root,
                "legacy and id-keyed coordinators disagree; the operator preserves both and chooses the intended session while Resolute is stopped",
            ));
        }
        held.insert(id.id_text().to_string(), session.clone());
        held.remove(key);
    }
    if held != before {
        write(data_root, &held)?;
    }
    Ok(held)
}

pub(crate) const CLAIMS_FILE: &str = "coordinator-project-claims.json";

fn claim_repair(data_root: &Path, why: impl std::fmt::Display) -> String {
    format!("{} is not usable coordinator ownership bookkeeping ({why}). The operator keeps a copy, then repairs or restores its matching ownership record, or deletes this ownership file, while Resolute is stopped. After deletion, the next list change captures ownership again from the current list, assigning only rows whose keys exactly name folders still held by those projects. Coordinator access is unavailable until the ownership record is usable. Do not retry. Project-list changes remain available.", data_root.join(CLAIMS_FILE).display())
}

fn claims(data_root: &Path) -> Result<Option<BTreeMap<String, Option<ProjectId>>>, String> {
    let path = data_root.join(CLAIMS_FILE);
    let Some(value) = super::a_list_it_can_read(&path).map_err(|why| claim_repair(data_root, why))? else { return Ok(None); };
    if value["version"] != 1 || value.as_object().is_none_or(|object| object.len() != 2) {
        return Err(claim_repair(data_root, "unsupported ownership format"));
    }
    let owners = value["owners"].as_object().ok_or_else(|| claim_repair(data_root, "legacy coordinator ownership is missing"))?;
    let mut held = BTreeMap::new();
    for (folder, owner) in owners {
        if !Path::new(folder).is_absolute() {
            return Err(claim_repair(data_root, "a legacy coordinator folder is not absolute"));
        }
        let owner = if owner.is_null() { None } else {
            Some(ProjectId::id_named(owner.as_str().ok_or_else(|| claim_repair(data_root, "a coordinator owner is not a string"))?).map_err(|why| claim_repair(data_root, why))?)
        };
        held.insert(folder.clone(), owner);
    }
    Ok(Some(held))
}

pub(crate) fn capture_held(data_root: &Path, projects: &[(ProjectId, std::path::PathBuf, bool)]) -> Result<BTreeMap<String, Option<ProjectId>>, String> {
    let path = data_root.join(CLAIMS_FILE);
    if matches!(std::fs::symlink_metadata(&path), Err(why) if why.kind() == std::io::ErrorKind::NotFound)
        && matches!(std::fs::symlink_metadata(data_root.join(COORDINATORS_FILE)), Err(why) if why.kind() == std::io::ErrorKind::NotFound)
    {
        return Ok(BTreeMap::new());
    }
    let lock = crate::storage::lock::exclusive(&path);
    if !lock.was_taken() { return Err(claim_repair(data_root, "its ownership record could not be locked")); }
    let before = claims(data_root)?;
    let initial = before.is_none();
    let mut owners = before.clone().unwrap_or_default();
    if owners.values().flatten().any(|owner| !projects.iter().any(|(id, _, _)| id == owner)) {
        return Err(claim_repair(data_root, "a saved owner is missing from the project registry"));
    }
    let mut eligible = BTreeMap::<String, Vec<&ProjectId>>::new();
    for (id, folder, still_own) in projects {
        let entries = eligible.entry(folder.display().to_string()).or_default();
        if *still_own { entries.push(id); }
    }
    for (key, session) in read(data_root)? {
        if !session.is_string() { return Err(repair(data_root, "a coordinator session id is not a string")); }
        if !Path::new(&key).is_absolute() {
            ProjectId::id_named(&key).map_err(|why| repair(data_root, why))?;
            continue;
        }
        owners.entry(key.clone()).or_insert_with(|| {
            if initial {
                eligible.get(&key).filter(|ids| ids.len() == 1).map(|ids| ids[0].clone())
            } else { None }
        });
    }
    if before.as_ref() != Some(&owners) {
        let saved = owners.iter().map(|(folder, id)| (folder.clone(), id.as_ref().map(|id| json!(id.id_text())).unwrap_or(Value::Null))).collect::<Map<_, _>>();
        crate::storage::atomic::write_replace(&path, json!({"version":1,"owners":saved}).to_string().as_bytes(), crate::storage::perms::Policy::configured_for_operator(), crate::storage::perms::Class::Data).map_err(|why| claim_repair(data_root, why))?;
    }
    Ok(owners)
}

fn owners(data_root: &Path) -> Result<BTreeMap<String, Option<ProjectId>>, String> {
    let projects = super::identity::memory_owners(data_root)?;
    capture_held(data_root, &projects)
}

pub struct Held {
    _lock: crate::storage::lock::Guard,
    data_root: std::path::PathBuf,
}

impl Held {
    pub fn recorded(&self, root: &Path) -> Result<Option<String>, String> {
        let Some(id) = live_id(&self.data_root, root)? else { return Ok(None); };
        Ok(read(&self.data_root)?.get(id.id_text()).and_then(Value::as_str).map(str::to_string))
    }

    pub fn set(&self, root: &Path, session: &str) -> Result<(), String> {
        let id = live_id(&self.data_root, root)?.ok_or_else(|| project_required(root))?;
        set_locked(&self.data_root, &id, session)
    }
}

pub fn coordinators_held(data_root: &Path) -> Result<Held, String> {
    let owners = owners(data_root)?;
    let lock = crate::storage::lock::exclusive(&data_root.join(COORDINATORS_FILE));
    if !lock.was_taken() { return Err(super::not_locked(&data_root.join(COORDINATORS_FILE))); }
    migrate_locked(data_root, &owners)?;
    Ok(Held { _lock: lock, data_root: data_root.to_path_buf() })
}

fn live_id(data_root: &Path, root: &Path) -> Result<Option<ProjectId>, String> {
    Ok(super::identity::project_held_at(data_root, root)?
        .filter(|(_, status)| *status != Status::Removed)
        .map(|(id, _)| id))
}

pub fn the_coordinator_recorded(data_root: &Path, root: &Path) -> Result<Option<String>, String> {
    let Some(id) = live_id(data_root, root)? else { return Ok(None); };
    let held = read(data_root)?;
    let owners = claims(data_root)?.unwrap_or_default();
    let mut recorded = None;
    for (key, value) in &held {
        let session = value.as_str().ok_or_else(|| repair(data_root, "a session id is not a string"))?;
        let owned = if Path::new(key).is_absolute() {
            owners.get(key).is_some_and(|owner| owner.as_ref() == Some(&id))
        } else {
            ProjectId::id_named(key).map_err(|why| repair(data_root, why))? == id
        };
        if owned {
            if recorded.as_deref().is_some_and(|previous| previous != session) {
                return Err(repair(data_root, "legacy and id-keyed coordinators disagree; the operator preserves both and chooses the intended session while Resolute is stopped"));
            }
            recorded = Some(session.to_string());
        }
    }
    Ok(recorded)
}

pub fn coordinator_of(data_root: &Path, root: &Path) -> Option<String> {
    the_coordinator_recorded(data_root, root).ok().flatten()
}

fn set_locked(data_root: &Path, id: &ProjectId, session: &str) -> Result<(), String> {
    let mut held = read(data_root)?;
    held.insert(id.id_text().to_string(), json!(session));
    write(data_root, &held)
}

pub fn set_coordinator(data_root: &Path, root: &Path, session: &str) -> Result<(), String> {
    if live_id(data_root, root)?.is_none() { return Err(project_required(root)); }
    coordinators_held(data_root)?.set(root, session)
}

pub fn make_coordinator(data_root: &Path, root: &Path, session: &str) -> Result<(), String> {
    set_coordinator(data_root, root, session)
}

pub(super) fn forget_id(data_root: &Path, id: &ProjectId) -> Result<(), String> {
    let owners = match owners(data_root) {
        Ok(owners) => owners,
        Err(why) => {
            crate::output::tell_whoever_acted(&why.to_string());
            BTreeMap::new()
        }
    };
    let lock = crate::storage::lock::exclusive(&data_root.join(COORDINATORS_FILE));
    if !lock.was_taken() { return Err(super::not_locked(&data_root.join(COORDINATORS_FILE))); }
    let mut held = read(data_root)?;
    let before = held.clone();
    held.retain(|key, _| key != id.id_text() && !(Path::new(key).is_absolute() && owners.get(key).is_some_and(|owner| owner.as_ref() == Some(id))));
    if held != before { write(data_root, &held)?; }
    Ok(())
}

pub fn this_session_coordinates(
    data_root: &Path,
    root: &Path,
    session: &str,
    at_work: impl Fn(&str) -> bool,
) -> Result<Option<String>, String> {
    let Some(id) = live_id(data_root, root)? else {
        return Ok(None);
    };
    let owners = owners(data_root)?;
    let held = crate::storage::lock::exclusive_within(
        &data_root.join(COORDINATORS_FILE),
        std::time::Duration::ZERO,
    );
    if !held.was_taken() {
        return Ok(None);
    }
    let recorded = migrate_locked(data_root, &owners)?
        .get(id.id_text())
        .and_then(Value::as_str)
        .map(str::to_string);
    if recorded
        .as_deref()
        .is_some_and(|id| id == session || at_work(id))
    {
        return Ok(None);
    }
    if let Some(ended) = recorded {
        let seal = super::Seal::of_data_root(data_root)?;
        if let Some(said) =
            super::a_handoff_it_did_not_write(&super::read_log(root, &seal)?, &ended)
        {
            super::append_record(
                root,
                &seal,
                &super::Who::the_daemon(),
                super::Action::Note {
                    card: None,
                    text: said,
                    kind: super::NoteKind::Handoff,
                    options: Vec::new(),
                    to: None,
                    answers: None,
                },
                super::log_clock_now(),
            )?;
        }
    }
    set_locked(data_root, &id, session)?;
    Ok(Some(super::you_coordinate(&super::the_project_name(root))))
}

#[cfg(test)]
pub(super) fn coordinators(data_root: &Path) -> Map<String, Value> {
    read(data_root).unwrap_or_default()
}

#[cfg(test)]
mod project_identity_coordinator_gates {
    use crate::projects::*;
    use std::path::PathBuf;
    struct Home {
        root: PathBuf,
        data: PathBuf,
        old: PathBuf,
        new: PathBuf,
    }
    impl Home {
        fn new() -> Self {
            let root = crate::storage::scratch::root().join(crate::session::live::new_id());
            let data = root.join("data");
            let old = root.join("old");
            let new = root.join("new");
            std::fs::create_dir_all(&data).unwrap();
            std::fs::create_dir(&old).unwrap();
            std::fs::write(
                data.join("projects.json"),
                serde_json::json!([old]).to_string(),
            )
            .unwrap();
            std::fs::write(
                data.join(COORDINATORS_FILE),
                serde_json::json!({(old.to_str().unwrap()):"s_held"}).to_string(),
            )
            .unwrap();
            Self {
                root,
                data,
                old,
                new,
            }
        }
        fn move_record(&self) -> identity::ProjectId {
            let id = identity::id_of(&self.data, &self.old).unwrap().unwrap();
            assert_eq!(
                the_coordinator_recorded(&self.data, &self.old)
                    .unwrap()
                    .as_deref(),
                Some("s_held")
            );
            drop(coordinators_held(&self.data).unwrap());
            std::fs::rename(&self.old, &self.new).unwrap();
            std::fs::create_dir(&self.old).unwrap();
            let path = self.data.join("projects.json");
            let mut value: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            value["projects"][0]["folder"] = serde_json::json!(self.new);
            std::fs::write(&path, value.to_string()).unwrap();
            let fresh = identity::listed_as(&self.data, &self.old).unwrap();
            assert_ne!(fresh, id);
            id
        }
    }
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
    #[test]
    fn project_identity_coordinator_a_late_legacy_row_is_not_assigned_to_the_previous_owner() {
        let home = Home::new();
        std::fs::remove_file(home.data.join(COORDINATORS_FILE)).unwrap();
        let id = identity::id_of(&home.data, &home.old).unwrap().unwrap();
        assert_eq!(the_coordinator_recorded(&home.data, &home.old).unwrap(), None);
        std::fs::rename(&home.old, &home.new).unwrap();
        let path = home.data.join("projects.json");
        let mut value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        value["projects"][0]["folder"] = serde_json::json!(home.new);
        std::fs::write(&path, value.to_string()).unwrap();
        std::fs::create_dir(&home.old).unwrap();
        let fresh = identity::listed_as(&home.data, &home.old).unwrap();
        assert_ne!(fresh, id);
        let late = serde_json::json!({(home.old.to_str().unwrap()):"s_later"}).to_string();
        std::fs::write(home.data.join(COORDINATORS_FILE), &late).unwrap();
        assert_eq!(the_coordinator_recorded(&home.data, &home.new).unwrap(), None);
        assert_eq!(the_coordinator_recorded(&home.data, &home.old).unwrap(), None);
        assert_eq!(std::fs::read_to_string(home.data.join(COORDINATORS_FILE)).unwrap(), late);
    }

    #[test]
    fn project_identity_coordinator_moves_with_the_id_and_not_the_old_path() {
        let home = Home::new();
        let id = home.move_record();
        assert_eq!(
            the_coordinator_recorded(&home.data, &home.new)
                .unwrap()
                .as_deref(),
            Some("s_held")
        );
        assert_eq!(
            the_coordinator_recorded(&home.data, &home.old).unwrap(),
            None
        );
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(home.data.join(COORDINATORS_FILE)).unwrap())
                .unwrap();
        assert_eq!(value[id.id_text()], "s_held");
        assert!(value.get(home.old.to_str().unwrap()).is_none());
    }
    #[test]
    fn project_identity_coordinator_a_restored_old_home_is_migrated_again() {
        let home = Home::new();
        for _ in 0..2 {
            let _ = std::fs::remove_dir_all(&home.data);
            std::fs::create_dir(&home.data).unwrap();
            std::fs::write(
                home.data.join("projects.json"),
                serde_json::json!([home.old]).to_string(),
            )
            .unwrap();
            std::fs::write(
                home.data.join(COORDINATORS_FILE),
                serde_json::json!({(home.old.to_str().unwrap()):"s_held"}).to_string(),
            )
            .unwrap();
            let id = identity::id_of(&home.data, &home.old).unwrap().unwrap();
            assert_eq!(
                the_coordinator_recorded(&home.data, &home.old)
                    .unwrap()
                    .as_deref(),
                Some("s_held")
            );
            drop(coordinators_held(&home.data).unwrap());
            let value: serde_json::Value =
                serde_json::from_slice(&std::fs::read(home.data.join(COORDINATORS_FILE)).unwrap())
                    .unwrap();
            assert_eq!(value[id.id_text()], "s_held");
        }
    }
    #[test]
    fn project_identity_coordinator_conflicts_preserve_the_complete_record() {
        let home = Home::new();
        let id = identity::id_of(&home.data, &home.old).unwrap().unwrap();
        let text =
            serde_json::json!({(home.old.to_str().unwrap()):"s_legacy",(id.id_text()):"s_current"})
                .to_string();
        std::fs::write(home.data.join(COORDINATORS_FILE), &text).unwrap();
        let why = the_coordinator_recorded(&home.data, &home.old).unwrap_err();
        assert!(why.contains("operator"), "{why}");
        assert_eq!(
            std::fs::read_to_string(home.data.join(COORDINATORS_FILE)).unwrap(),
            text
        );
    }
    #[test]
    fn project_identity_coordinator_a_new_registration_cannot_adopt_an_unowned_row() {
        let home = Home::new();
        std::fs::remove_file(home.data.join("projects.json")).unwrap();
        identity::listed_as(&home.data, &home.old).unwrap();
        assert_eq!(
            the_coordinator_recorded(&home.data, &home.old).unwrap(),
            None
        );
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(home.data.join(COORDINATORS_FILE)).unwrap())
                .unwrap();
        assert_eq!(value[home.old.to_str().unwrap()], "s_held");
    }
    #[test]
    fn project_identity_coordinator_a_legacy_alias_is_not_reassigned_after_capture() {
        let home = Home::new();
        let other = home.root.join("other");
        let alias = home.root.join("alias");
        let _ = std::fs::remove_file(home.data.join("coordinator-project-claims.json"));
        std::fs::create_dir(&other).unwrap();
        std::os::unix::fs::symlink(&home.old, &alias).unwrap();
        std::fs::write(home.data.join("projects.json"), serde_json::json!([home.old,other]).to_string()).unwrap();
        std::fs::write(home.data.join(COORDINATORS_FILE), serde_json::json!({(home.old.to_str().unwrap()):"s_held",(alias.to_str().unwrap()):"s_held"}).to_string()).unwrap();
        let original = identity::id_of(&home.data, &home.old).unwrap().unwrap();
        let foreign = identity::id_of(&home.data, &other).unwrap().unwrap();
        assert_ne!(original, foreign);
        std::fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&other, &alias).unwrap();
        assert_eq!(the_coordinator_recorded(&home.data, &other).unwrap(), None, "retargeted legacy alias reassigned the coordinator");
        assert_eq!(the_coordinator_recorded(&home.data, &home.old).unwrap().as_deref(), Some("s_held"));
    }

    #[test]
    fn project_identity_coordinator_an_alias_retargeted_before_capture_has_no_foreign_owner() {
        let home = Home::new();
        let other = home.root.join("other");
        let alias = home.root.join("alias");
        let _ = std::fs::remove_file(home.data.join("coordinator-project-claims.json"));
        std::fs::create_dir(&other).unwrap();
        std::os::unix::fs::symlink(&home.old, &alias).unwrap();
        std::fs::write(home.data.join("projects.json"), serde_json::json!([home.old,other]).to_string()).unwrap();
        std::fs::write(home.data.join(COORDINATORS_FILE), serde_json::json!({(home.old.to_str().unwrap()):"s_held",(alias.to_str().unwrap()):"s_held"}).to_string()).unwrap();
        std::fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&other, &alias).unwrap();
        assert_eq!(the_coordinator_recorded(&home.data, &home.old).unwrap().as_deref(), Some("s_held"), "the canonical legacy coordinator control was not read");
        assert_eq!(the_coordinator_recorded(&home.data, &other).unwrap(), None, "an alias retargeted before capture assigned another project's coordinator");
    }

}

#[cfg(test)]
mod coordinator_notice_gates {
    #[test]
    fn coordinator_release_an_unowned_row_is_said_once_with_a_working_remedy() {
        let root = crate::storage::scratch::root().join(crate::session::live::new_id());
        let row = root.join("unowned").display().to_string();
        let first = super::unowned_notice(&root, &row).expect("the first unowned-row notice was lost");
        assert!(super::unowned_notice(&root, &row).is_none(), "an unchanged unowned row was reported again");
        assert!(first.contains("The operator") && first.contains("removes") && first.contains(&row) && first.contains("coordinators.json") && first.contains("stopped"), "the notice did not name a working operator action: {first}");
    }
}

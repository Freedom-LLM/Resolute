use serde_json::Value;
use std::path::Path;

pub const PROJECT_ID: &str = "project_id";

pub fn with_the_folder_of_its_id(data_root: &Path, line: &str) -> Result<String, String> {
    let Ok(Value::Object(mut sent)) = serde_json::from_str::<Value>(line.trim()) else {
        return Ok(line.to_string());
    };
    if sent.get("type").and_then(Value::as_str) == Some("project.accept") {
        return Ok(line.to_string());
    }
    let Some(named) = sent.remove(PROJECT_ID) else {
        return Ok(line.to_string());
    };
    let Some(raw) = named.as_str().map(str::trim).filter(|raw| !raw.is_empty()) else {
        return Err(format!("`{PROJECT_ID}` must be the id of a project the Projects page lists, so nothing was done. Reload the Projects page, then act again."));
    };
    let unknown = || format!("No project with the id `{raw}` is in Resolute's projects list, so nothing was done. It may have been removed or made a new project since this page last read the list; reload the Projects page, then act again.");
    let id = crate::projects::identity::ProjectId::id_named(raw).map_err(|_| unknown())?;
    let folder = crate::projects::identity::folder_of(data_root, &id)?.ok_or_else(unknown)?;
    if crate::projects::identity::status_of(data_root, &id)? == Some(crate::projects::identity::Status::Removed) {
        return Err(format!("The project `{raw}` was removed from Resolute, so nothing was done: {} is kept as history only. Reload the Projects page; the operator makes it a project again with New project on the Projects page, as admin (signed in to the page with the user password), choosing this folder as its location.", folder.display()));
    }
    let a_move = sent.get("type").and_then(Value::as_str) == Some("project.move");
    if !a_move && crate::projects::identity::project_held_at(data_root, &folder).ok().flatten().map(|(held, _)| held) != Some(id.clone()) {
        return Err(format!("{} Nothing was done; reload the Projects page, then act again.", crate::projects::identity::a_folder_not_its_own_said(&id, &folder)));
    }
    let folder = folder.display().to_string();
    if let Some(path) = sent.get("project_path").and_then(Value::as_str).map(str::trim).filter(|path| !path.is_empty())
        && crate::projects::identity::held_form(Path::new(path)).ok().as_deref() != Some(folder.as_str())
    {
        return Err(format!("This names the project `{raw}` and the folder {path}, but that project's folder is {folder}, so nothing was done. Reload the Projects page, then act again."));
    }
    sent.insert("project_path".to_string(), Value::from(folder));
    Ok(Value::Object(sent).to_string())
}

pub struct Listed {
    pub projects: Vec<Value>,
    pub history: Vec<Value>,
    pub copies: Vec<Value>,
}

fn a_copy(data_root: &Path, folder: &Path) -> Option<Value> {
    let id = crate::projects::identity::copy_of(data_root, folder).ok().flatten()?;
    let original = crate::projects::identity::folder_of(data_root, &id).ok().flatten()?;
    Some(serde_json::json!({
        "path": folder.display().to_string(),
        "copy_of": {
            PROJECT_ID: id.id_text(),
            "project_path": original.display().to_string(),
            "name": crate::projects::the_project_name(&original),
        },
        "keeps": crate::projects::identity::A_COPY_KEEPS_ITS_SECRETS,
    }))
}

pub fn keyed_by_id(data_root: &Path, rows: Vec<Value>) -> Listed {
    let mut out: Vec<Value> = Vec::with_capacity(rows.len());
    let mut history: Vec<Value> = Vec::new();
    let mut copies: Vec<Value> = Vec::new();
    for mut row in rows {
        let path = row.get("path").and_then(Value::as_str).unwrap_or_default().to_string();
        let held = crate::projects::identity::project_held_at(data_root, Path::new(&path)).ok().flatten();
        let Some(id) = held.filter(|(_, status)| *status != crate::projects::identity::Status::Removed).map(|(id, _)| id) else {
            if let Some(copy) = a_copy(data_root, Path::new(&path)) {
                copies.push(copy);
                continue;
            }
            row[PROJECT_ID] = Value::Null;
            history.push(row);
            continue;
        };
        if let Ok(Some(folder)) = crate::projects::identity::folder_of(data_root, &id) {
            row["path"] = Value::from(folder.display().to_string());
        }
        let id = id.id_text().to_string();
        row[PROJECT_ID] = Value::from(id.as_str());
        let Some(held) = out.iter_mut().find(|held| held.get(PROJECT_ID).and_then(Value::as_str) == Some(id.as_str())) else {
            out.push(row);
            continue;
        };
        let count = |row: &Value, key: &str| row.get(key).and_then(Value::as_u64).unwrap_or(0);
        held["sessions"] = Value::from(count(held, "sessions") + count(&row, "sessions"));
        held["live"] = Value::from(count(held, "live") + count(&row, "live"));
        held["exists"] = Value::from(held.get("exists").and_then(Value::as_bool) == Some(true) || row.get("exists").and_then(Value::as_bool) == Some(true));
        if let Some(more) = row.get_mut("rows").and_then(Value::as_array_mut).map(std::mem::take)
            && let Some(rows) = held.get_mut("rows").and_then(Value::as_array_mut)
        {
            rows.extend(more);
        }
        let later = row.get("last_activity").and_then(Value::as_str).unwrap_or_default();
        if later > held.get("last_activity").and_then(Value::as_str).unwrap_or_default() {
            held["last_activity"] = Value::from(later);
        }
    }
    Listed { projects: out, history, copies }
}

pub const A_PASSWORD_ACT_IS_NOT_TAKEN_ON_THE_SOCKET: &str = "Accepting a folder as a project is done with Accept on the Projects page or with `resolute project accept` on the operator's own terminal, and moving a project on the Projects page once moving is available; each asks for the user password, and the control socket does not take a password for either. Nothing was changed.";

pub struct MoveSaid {
    pub reply: Value,
    pub from: String,
    pub to: String,
}

pub const THE_MOVE_IS_HELD: Option<&str> = Some(crate::projects::MOVING_A_PROJECT_IS_NOT_AVAILABLE_YET);

pub fn move_the_project(data_root: &Path, old: &str, new: &str, password: &str, from: &str, open_beneath: crate::projects::lifecycle::OpenBeneath, held: Option<&str>) -> Result<MoveSaid, String> {
    if let Some(held) = held {
        return Err(held.to_string());
    }
    let old = Path::new(old.trim());
    let typed = new.trim();
    let new = crate::config::load::expand_home(typed);
    if !old.is_absolute() || !new.is_absolute() {
        return Err(format!("The move needs the full path of the project's old folder and of its new one, so nothing was moved; `{typed}` is not a full path. Type the new folder as a path such as /home/you/work, then move again."));
    }
    if password.is_empty() {
        return Err("A move needs your user password, so nothing was moved. Type it in the move, then move again.".to_string());
    }
    super::credentials::check_sign_in_password(data_root, password, from)?;
    let moved = crate::projects::identity::moved(data_root, old, &new, open_beneath)?;
    Ok(MoveSaid {
        reply: serde_json::json!({
            PROJECT_ID: moved.project_id.id_text(),
            "project_path": moved.to.display().to_string(),
            "from": moved.from.display().to_string(),
        }),
        from: moved.from.display().to_string(),
        to: moved.to.display().to_string(),
    })
}

pub fn the_page_accepts_the_held_folder(data_root: &Path, raw_id: &str, folder: &str, token: &str, (password, typed_at): (&str, &str), open_beneath: crate::projects::lifecycle::OpenBeneath, drain: std::time::Duration) -> Result<Value, String> {
    let raw_id = raw_id.trim();
    let id = crate::projects::identity::ProjectId::id_named(raw_id)
        .map_err(|why| format!("`{raw_id}` is not a project id ({why}), so nothing was accepted. Reload the Projects page, then accept the folder it holds for you."))?;
    let folder = Path::new(folder.trim());
    let held = crate::projects::identity::held_form(folder).map(std::path::PathBuf::from).unwrap_or_else(|_| folder.to_path_buf());
    let _accepting = crate::projects::lifecycle::moving(data_root, &held, "accepted", &|_| Vec::new(), drain)?;
    let accepted = crate::projects::identity::accepted_as_the_project_from(data_root, &id, token.trim(), folder, password, open_beneath, typed_at)?;
    Ok(serde_json::json!({PROJECT_ID: accepted.id.id_text(), "project_path": accepted.folder.display().to_string(), "accepted": true}))
}

pub fn a_new_project_of_the_copy(data_root: &Path, path: &str, name: &str) -> Result<Value, String> {
    let folder = crate::projects::project_folder(path)?;
    let name = name.trim();
    if name.is_empty() {
        return Err("A new project made of a copy needs its own name, so nothing was made. Type the new project's name, then make it again.".to_string());
    }
    let id = crate::projects::identity::made_new_from_copy(data_root, &folder, name)?;
    Ok(serde_json::json!({PROJECT_ID: id.id_text(), "project_path": folder.display().to_string(), "created": true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(tag: &str) -> PathBuf {
        let base = crate::storage::scratch::root().join(format!("project-ids-{tag}-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(base.join("home")).unwrap();
        std::fs::create_dir_all(base.join("lighthouse")).unwrap();
        std::fs::create_dir_all(base.join("harbor")).unwrap();
        std::fs::canonicalize(base).unwrap()
    }

    fn listed(base: &Path, folders: &[&str]) -> Vec<String> {
        folders
            .iter()
            .map(|name| crate::projects::identity::listed_as(&base.join("home"), &base.join(name)).expect("the folder is listed").id_text().to_string())
            .collect()
    }

    fn sent(line: &str) -> Value {
        serde_json::from_str(line).unwrap()
    }

    #[test]
    fn a_page_naming_a_project_by_its_id_acts_on_the_folder_the_list_holds_for_it() {
        let base = scratch("named");
        let ids = listed(&base, &["lighthouse", "harbor"]);
        let line = json_line(&[("type", "project.close"), (PROJECT_ID, &ids[1])]);
        let read = sent(&with_the_folder_of_its_id(&base.join("home"), &line).unwrap());
        assert_eq!(read["project_path"], base.join("harbor").display().to_string(), "the id did not decide the folder: {read}");
        assert!(read.get(PROJECT_ID).is_none(), "the id travels on past the step that read it: {read}");
        let parsed = crate::daemon::protocol::ClientMessage::parse(&read.to_string()).unwrap();
        assert_eq!(parsed, crate::daemon::protocol::ClientMessage::ProjectClose { project_path: base.join("harbor").display().to_string() });
        let both = json_line(&[("type", "project.board"), (PROJECT_ID, &ids[0]), ("project_path", &base.join("lighthouse").display().to_string())]);
        assert_eq!(sent(&with_the_folder_of_its_id(&base.join("home"), &both).unwrap())["project_path"], base.join("lighthouse").display().to_string());
        std::os::unix::fs::symlink(base.join("lighthouse"), base.join("lamp")).unwrap();
        let spelled = json_line(&[("type", "project.board"), (PROJECT_ID, &ids[0]), ("project_path", &format!("{}/", base.join("lamp").display()))]);
        assert_eq!(sent(&with_the_folder_of_its_id(&base.join("home"), &spelled).unwrap())["project_path"], base.join("lighthouse").display().to_string(), "another spelling of the project's own folder is refused");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn an_id_the_list_does_not_hold_or_a_folder_that_is_not_its_own_is_refused_and_says_what_to_do() {
        let base = scratch("refused");
        let ids = listed(&base, &["lighthouse", "harbor"]);
        let unknown = json_line(&[("type", "project.close"), (PROJECT_ID, "0123456789abcdef0123456789abcdef")]);
        let said = with_the_folder_of_its_id(&base.join("home"), &unknown).unwrap_err();
        assert!(said.contains("0123456789abcdef0123456789abcdef") && said.contains("nothing was done") && said.contains("reload the Projects page"), "{said}");
        let other = json_line(&[("type", "project.remove"), (PROJECT_ID, &ids[0]), ("project_path", &base.join("harbor").display().to_string())]);
        let said = with_the_folder_of_its_id(&base.join("home"), &other).unwrap_err();
        assert!(said.contains(&base.join("lighthouse").display().to_string()) && said.contains("nothing was done") && said.contains("Reload the Projects page"), "{said}");
        let empty = json_line(&[("type", "project.remove"), (PROJECT_ID, " ")]);
        assert!(with_the_folder_of_its_id(&base.join("home"), &empty).is_err(), "an empty id was read as no id");
        let plain = json_line(&[("type", "project.remove"), ("project_path", &base.join("harbor").display().to_string())]);
        assert_eq!(with_the_folder_of_its_id(&base.join("home"), &plain).unwrap(), plain, "control: a line naming no id is changed");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_projects_list_holds_only_what_the_id_list_holds_one_project_one_row() {
        let base = scratch("rows");
        let ids = listed(&base, &["lighthouse"]);
        std::os::unix::fs::symlink(base.join("lighthouse"), base.join("lamp")).unwrap();
        let row = |path: &Path, sessions: u64, session: &str, last: &str| {
            serde_json::json!({"path": path.display().to_string(), "exists": true, "sessions": sessions, "live": 1, "last_activity": last, "rows": [{"session_id": session}]})
        };
        let rows = vec![
            row(&base.join("lighthouse"), 2, "s_one", "2"),
            row(&base.join("harbor"), 1, "s_two", "1"),
            row(&base.join("lamp"), 1, "s_three", "3"),
            serde_json::json!({"path": base.join("gone").display().to_string(), "exists": false, "sessions": 1, "live": 0, "last_activity": "0", "rows": [{"session_id": "s_four"}]}),
        ];
        let out = keyed_by_id(&base.join("home"), rows);
        let history = out.history;
        let out = out.projects;
        assert_eq!(out.len(), 1, "one project drawn as two rows, or a folder the id list does not hold drawn as a project: {out:?}");
        assert_eq!(history.len(), 2, "a folder's history dropped: {history:?}");
        assert_eq!(out[0][PROJECT_ID], ids[0]);
        assert_eq!(out[0]["sessions"], 3);
        assert_eq!(out[0]["live"], 2);
        assert_eq!(out[0]["last_activity"], "3");
        assert_eq!(out[0]["rows"].as_array().map(Vec::len), Some(2));
        assert_eq!(out[0]["path"], base.join("lighthouse").display().to_string(), "a project's row shows a session's spelling of its folder, not the folder the id list holds: {out:?}");
        for (at, name) in [(0, "harbor"), (1, "gone")] {
            assert_eq!(history[at]["path"], base.join(name).display().to_string(), "the history of a folder the id list does not hold is not kept: {history:?}");
            assert_eq!(history[at][PROJECT_ID], Value::Null, "a folder the id list does not hold is given an id, so it is drawn as a project: {history:?}");
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_removed_project_is_history_on_the_page_not_a_project() {
        let base = scratch("removed");
        listed(&base, &["lighthouse", "harbor"]);
        let home = base.join("home");
        crate::projects::remove_project(&home, &base.join("harbor"), &|_| Vec::new()).unwrap();
        let rows = ["lighthouse", "harbor"].map(|name| serde_json::json!({"path": base.join(name).display().to_string(), "exists": true, "sessions": 1, "live": 0, "last_activity": "1", "rows": []}));
        let out = keyed_by_id(&home, rows.to_vec());
        assert_eq!(out.projects.len(), 1, "a removed project is drawn as a project: {:?}", out.projects);
        assert!(out.projects[0][PROJECT_ID].is_string(), "control: a project that was not removed has no id on the page: {:?}", out.projects);
        assert_eq!(out.history.len(), 1, "a removed project's sessions are not kept as history: {:?}", out.history);
        assert_eq!(out.history[0][PROJECT_ID], Value::Null, "a removed project is drawn with its id: {:?}", out.history);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn an_id_whose_project_was_removed_or_whose_folder_is_not_its_own_any_more_acts_on_no_folder() {
        let base = scratch("not-its-own");
        let ids = listed(&base, &["lighthouse", "harbor"]);
        let home = base.join("home");
        let board = |id: &str| with_the_folder_of_its_id(&home, &json_line(&[("type", "project.ask"), (PROJECT_ID, id), ("text", "carry on")]));
        assert_eq!(sent(&board(&ids[0]).unwrap())["project_path"], base.join("lighthouse").display().to_string(), "control: a listed project's id does not reach its folder");
        crate::projects::remove_project(&home, &base.join("harbor"), &|_| Vec::new()).unwrap();
        let removed = board(&ids[1]);
        std::fs::rename(base.join("lighthouse"), base.join("lighthouse.old")).unwrap();
        std::fs::create_dir_all(base.join("lighthouse")).unwrap();
        let replaced = board(&ids[0]);
        std::fs::remove_dir_all(&base).unwrap();
        let removed = removed.expect_err("a removed project's id still reached its old folder, so a stale page acts on whatever is there now");
        assert!(removed.contains(&ids[1]) && removed.contains("was removed") && removed.contains("nothing was done") && removed.contains("New project"), "{removed}");
        let replaced = replaced.expect_err("the id of a project whose folder was replaced reached the new folder in its place");
        assert!(replaced.contains(&ids[0]) && replaced.contains("Nothing was done") && replaced.contains("resolute project remove --id"), "{replaced}");
    }

    #[test]
    fn a_move_names_by_its_id_a_project_whose_folder_is_not_its_own_and_nothing_else_does() {
        let base = scratch("move-by-id");
        let ids = listed(&base, &["lighthouse"]);
        let home = base.join("home");
        std::fs::rename(base.join("lighthouse"), base.join("lighthouse.old")).unwrap();
        std::fs::create_dir_all(base.join("lighthouse")).unwrap();
        let line = |kind: &str| with_the_folder_of_its_id(&home, &json_line(&[("type", kind), (PROJECT_ID, &ids[0]), ("to", "/elsewhere"), ("password", "x")]));
        let moving = line("project.move");
        let asking = line("project.ask");
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!(sent(&moving.expect("a move by the id of a project whose folder was replaced is refused, so the project can never be moved to where it went"))["project_path"], base.join("lighthouse").display().to_string());
        assert!(asking.is_err(), "control: any other act by that id reaches the folder in its place");
    }

    fn a_project_with_a_board_moved_by_hand(base: &Path) -> (PathBuf, PathBuf, String) {
        let home = base.join("home");
        let work = base.join("beacon");
        std::fs::create_dir_all(&work).unwrap();
        let (old, _) = crate::projects::create_project(&home, base, None, Some(work.to_str().unwrap()), crate::projects::Template::Plain).expect("made");
        let seal = crate::projects::Seal::of_data_root(&home).unwrap();
        let asked = crate::projects::action_from_args("add", serde_json::json!({"title": "A goal"}).as_object().unwrap()).unwrap();
        crate::projects::append_record(&old, &seal, &crate::projects::Who::person("operator"), asked, 1_000).expect("recorded");
        let id = crate::projects::identity::listed_as(&home, &old).unwrap().id_text().to_string();
        let new = base.join("beacon-moved");
        std::fs::rename(&old, &new).unwrap();
        (old, new, id)
    }

    #[test]
    fn while_the_move_is_held_the_route_refuses_in_its_own_words_and_moves_nothing() {
        let base = scratch("move-held");
        let home = base.join("home");
        crate::daemon::credentials::set_the_password(&home, "a long enough passphrase").unwrap();
        let (old, new, id) = a_project_with_a_board_moved_by_hand(&base);
        let held_at = || crate::projects::identity::folder_of(&home, &crate::projects::identity::ProjectId::id_named(&id).unwrap()).unwrap();
        let before = held_at();
        let none_open = |_: &Path| Vec::<String>::new();
        let (old, new) = (old.display().to_string(), new.display().to_string());
        let refused = move_the_project(&home, &old, &new, "a long enough passphrase", "a page", &none_open, THE_MOVE_IS_HELD).err().expect("a held move went ahead");
        assert_eq!(refused, crate::projects::MOVING_A_PROJECT_IS_NOT_AVAILABLE_YET);
        assert_eq!(held_at(), before, "a held move changed where the project is");
        let opened = move_the_project(&home, &old, &new, "a long enough passphrase", "a page", &none_open, None).map(|said| said.reply);
        std::fs::remove_dir_all(&base).unwrap();
        let opened = opened.expect("control: the same move, once open, was refused");
        assert_eq!(opened[PROJECT_ID], id, "{opened}");
        assert_eq!(opened["project_path"], new, "{opened}");
    }

    #[test]
    fn an_open_move_without_the_user_password_or_a_full_path_moves_nothing_and_says_what_to_do() {
        let base = scratch("move");
        let home = base.join("home");
        crate::daemon::credentials::set_the_password(&home, "a long enough passphrase").unwrap();
        let (old, new, id) = a_project_with_a_board_moved_by_hand(&base);
        let (old, new) = (old.display().to_string(), new.display().to_string());
        let none_open = |_: &Path| Vec::<String>::new();
        let held_at = || crate::projects::identity::folder_of(&home, &crate::projects::identity::ProjectId::id_named(&id).unwrap()).unwrap();
        let before = held_at();
        let none = move_the_project(&home, &old, &new, "", "a page", &none_open, None).err().expect("a move with no password went ahead");
        assert!(none.contains("user password") && none.contains("nothing was moved"), "{none}");
        let wrong = move_the_project(&home, &old, &new, "not the passphrase", "a page", &none_open, None).err().expect("a move with the wrong password went ahead");
        assert!(!wrong.is_empty());
        let relative = move_the_project(&home, &old, "beacon-moved", "a long enough passphrase", "a page", &none_open, None).err().expect("a move to a relative path went ahead");
        assert!(relative.contains("`beacon-moved` is not a full path") && relative.contains("move again"), "{relative}");
        let open_there = |_: &Path| vec!["s_open".to_string()];
        let busy = move_the_project(&home, &old, &new, "a long enough passphrase", "a page", &open_there, None).err().expect("a move with a session open went ahead");
        assert!(!busy.is_empty());
        let after = held_at();
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!(after, before, "a refused move changed where the project is");
    }

    #[test]
    fn a_new_project_of_a_copy_without_a_name_makes_nothing_and_says_what_to_type() {
        let base = scratch("copy");
        let home = base.join("home");
        let said = a_new_project_of_the_copy(&home, &base.join("harbor").display().to_string(), "  ").expect_err("a copy was made a project with no name");
        assert!(said.contains("needs its own name") && said.contains("nothing was made"), "{said}");
        assert!(crate::projects::identity::id_of(&home, &base.join("harbor")).unwrap().is_none(), "a refused copy was given an id");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_copy_of_a_project_in_place_is_listed_as_a_copy_never_as_a_project() {
        let base = scratch("copy-listed");
        let home = base.join("home");
        let work = base.join("original");
        std::fs::create_dir_all(&work).unwrap();
        let (original, _) = crate::projects::create_project(&home, &base, None, Some(work.to_str().unwrap()), crate::projects::Template::Plain).expect("made");
        let seal = crate::projects::Seal::of_data_root(&home).unwrap();
        let asked = crate::projects::action_from_args("add", serde_json::json!({"title": "A goal"}).as_object().unwrap()).unwrap();
        crate::projects::append_record(&original, &seal, &crate::projects::Who::person("operator"), asked, 1_000).expect("recorded");
        let copy = base.join("copy");
        let records = crate::reporting::PROJECT_SUBDIR;
        std::fs::create_dir_all(copy.join(records)).unwrap();
        for entry in std::fs::read_dir(original.join(records)).unwrap().flatten() {
            if entry.file_type().unwrap().is_file() {
                std::fs::copy(entry.path(), copy.join(records).join(entry.file_name())).unwrap();
            }
        }
        let copy = std::fs::canonicalize(&copy).unwrap();
        let row = |path: &Path| serde_json::json!({"path": path.display().to_string(), "exists": true, "sessions": 1, "live": 0, "last_activity": "1", "rows": []});
        let listed = keyed_by_id(&home, vec![row(&original), row(&copy)]);
        assert_eq!(listed.projects.len(), 1, "a copy of a project is drawn as a project: {:?}", listed.projects);
        assert_eq!(listed.projects[0]["path"], original.display().to_string(), "control: the original is not drawn as a project");
        assert_eq!(listed.copies.len(), 1, "a copy of a project in place is not listed as a copy: {:?}", listed.copies);
        assert_eq!(listed.copies[0]["path"], copy.display().to_string());
        assert_eq!(listed.copies[0]["copy_of"]["project_path"], original.display().to_string(), "a copy does not name its original");
        assert_eq!(listed.copies[0]["copy_of"][PROJECT_ID], listed.projects[0][PROJECT_ID], "a copy names a project other than its original");
        assert_eq!(listed.copies[0]["keeps"], crate::projects::identity::A_COPY_KEEPS_ITS_SECRETS, "the page is not given the sentence that the copy keeps the original's secrets");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_page_accept_takes_the_lifecycle_guard_so_a_session_entering_beneath_the_folder_stops_it() {
        let base = scratch("accept-entering");
        let home = base.join("home");
        crate::daemon::credentials::set_the_password(&home, "a long enough passphrase").unwrap();
        let (old, new, id) = a_project_with_a_board_moved_by_hand(&base);
        std::fs::create_dir_all(old.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
        for entry in std::fs::read_dir(new.join(crate::reporting::PROJECT_SUBDIR)).unwrap().flatten() {
            if entry.file_type().unwrap().is_file() {
                std::fs::copy(entry.path(), old.join(crate::reporting::PROJECT_SUBDIR).join(entry.file_name())).unwrap();
            }
        }
        std::fs::create_dir_all(old.join("sub")).unwrap();
        let token = crate::projects::identity::needing_the_operator(&home).unwrap().into_iter().next().and_then(|held| held.token).expect("the control failed: the project is not held");
        let none_open = |_: &Path| Vec::<String>::new();
        let folder = old.display().to_string();
        let accept = || the_page_accepts_the_held_folder(&home, &id, &folder, &token, ("a long enough passphrase", "the paired device fixture"), &none_open, std::time::Duration::from_millis(60));
        let entering = crate::projects::lifecycle::admit_into(&home, &old.join("sub"), crate::projects::lifecycle::Entry::Session).expect("the control failed: a session could not enter beneath the folder");
        let busy = accept();
        drop(entering);
        let accepted = accept();
        std::fs::remove_dir_all(&base).unwrap();
        assert!(busy.as_ref().is_err_and(|why| why.contains("is busy") && why.contains("Nothing was changed")), "the page accepted the folder while a session was entering beneath it: {busy:?}");
        assert!(accepted.as_ref().is_ok_and(|said| said["accepted"] == true), "the control failed: with no session entering the folder was not accepted: {accepted:?}");
    }

    #[test]
    fn the_terminal_accept_takes_the_lifecycle_guard_so_a_session_entering_beneath_the_folder_stops_it() {
        let base = scratch("terminal-accept-entering");
        let home = base.join("home");
        crate::daemon::credentials::set_the_password(&home, "a long enough passphrase").unwrap();
        let (old, new, id) = a_project_with_a_board_moved_by_hand(&base);
        std::fs::create_dir_all(old.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
        for entry in std::fs::read_dir(new.join(crate::reporting::PROJECT_SUBDIR)).unwrap().flatten() {
            if entry.file_type().unwrap().is_file() {
                std::fs::copy(entry.path(), old.join(crate::reporting::PROJECT_SUBDIR).join(entry.file_name())).unwrap();
            }
        }
        std::fs::create_dir_all(old.join("sub")).unwrap();
        let token = crate::projects::identity::needing_the_operator(&home).unwrap().into_iter().next().and_then(|held| held.token).expect("the control failed: the project is not held");
        let id = crate::projects::identity::ProjectId::id_named(&id).unwrap();
        let none_open = |_: &Path| Vec::<String>::new();
        let accept = || crate::projects::identity::the_terminal_accepts_the_held_folder(&home, &id, &token, &old, "a long enough passphrase", &none_open, std::time::Duration::from_millis(60));
        let entering = crate::projects::lifecycle::admit_into(&home, &old.join("sub"), crate::projects::lifecycle::Entry::Session).expect("the control failed: a session could not enter beneath the folder");
        let busy = accept();
        drop(entering);
        let accepted = accept();
        std::fs::remove_dir_all(&base).unwrap();
        assert!(busy.as_ref().is_err_and(|why| why.contains("is busy") && why.contains("Nothing was changed")), "the terminal accepted the folder while a session was entering beneath it: {busy:?}");
        assert!(accepted.is_ok(), "the control failed: with no session entering the folder was not accepted: {accepted:?}");
    }

    fn json_line(fields: &[(&str, &str)]) -> String {
        Value::Object(fields.iter().map(|(key, value)| (key.to_string(), Value::from(*value))).collect()).to_string()
    }
}

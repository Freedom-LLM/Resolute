use crate::storage::{Layout, perms::Policy};
use crate::sandbox::redaction::Redactor;

pub fn project_text_policy(project: &std::path::Path) -> Result<(Redactor, Policy), String> {
    let config = crate::config::load_for_cwd(project).map_err(|err| format!("The text copy was not written because its project redaction policy could not be read: {err}. Run `resolute config check` in that project."))?;
    let (redactor, policy) = configured_text_policy(&config)?;
    let paths = match Layout::held_by_this_process() {
        Some(layout) => crate::config::load::Paths::discover_under(layout.root(), project),
        None => crate::config::load::Paths::try_discover(std::env::var_os("HOME").map(std::path::PathBuf::from).as_deref(), project)?,
    };
    Ok((crate::projects::credentials::seed(redactor, paths.project_dir.parent().unwrap_or(project), Some(&paths.user_dir))?, policy))
}

pub fn session_text_policy(layout: &Layout, id: &str) -> Result<(Redactor, Policy), String> {
    let meta = crate::session::Meta::read(layout, id).filter(|meta| meta.session_id == id).ok_or_else(|| format!("The session text copy was refused because {} is missing or unreadable. The operator must restore this session metadata from backup before retrying; no daemon-wide redaction policy was substituted.", layout.session_meta(id).display()))?;
    let project = std::path::PathBuf::from(meta.project_path);
    if !project.is_absolute() || !project.is_dir() {
        return Err("The session text copy was refused because its project directory is missing or unreadable. The operator must restore the recorded project directory before retrying; no daemon-wide redaction policy was substituted.".into());
    }
    text_policy_for_the_project(layout, &project)
}

fn text_policy_for_the_project(layout: &Layout, project: &std::path::Path) -> Result<(Redactor, Policy), String> {
    let paths = crate::config::load::Paths::discover_under(layout.root(), project);
    let config = crate::config::load(&paths).map_err(|err| format!("The session text copy was not written because its configuration could not be read: {err}. Run `resolute config check`."))?;
    let (redactor, policy) = configured_text_policy(&config)?;
    Ok((crate::projects::credentials::seed(redactor, &crate::config::load::nearest_project(project, layout.root()), Some(layout.root()))?, policy))
}

pub fn session_name_redactor(layout: &Layout, id: &str) -> Option<Redactor> {
    match session_text_policy(layout, id) {
        Ok((redactor, _)) => Some(redactor),
        Err(_) => redactor_for_a_removed_project(layout, id),
    }
}

fn redactor_for_a_removed_project(layout: &Layout, id: &str) -> Option<Redactor> {
    let meta = crate::session::Meta::read(layout, id).filter(|meta| meta.session_id == id)?;
    let project = std::path::PathBuf::from(meta.project_path);
    let removed = project.is_absolute() && std::fs::symlink_metadata(&project).is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound);
    if !removed {
        return None;
    }
    text_policy_for_the_project(layout, &project).ok().map(|(redactor, _)| redactor)
}

fn configured_text_policy(config: &crate::config::Config) -> Result<(Redactor, Policy), String> {
    let policy = Policy::from_config(config.get("file_permissions").and_then(|e| e.node.as_str()))?;
    Ok((crate::session::live::seeded_redactor(config), policy))
}

pub fn redact_copy_value(redactor: &Redactor, input: &serde_json::Value) -> serde_json::Value {
    let mut payload = serde_json::Map::new();
    payload.insert("copy".into(), input.clone());
    crate::sandbox::redaction::redact_payload(redactor, &mut payload);
    payload.remove("copy").unwrap()
}

pub fn json_lines(redactor: &Redactor, text: &str) -> String {
    text.lines().map(|line| {
        let clean = match serde_json::from_str(line) {
            Ok(parsed) => redact_copy_value(redactor, &parsed).to_string(),
            Err(_) => redactor.redact(line).0,
        };
        format!("{clean}\n")
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_mode_with(system: &str, user: &str) -> u32 {
        let dir = crate::storage::scratch::root().join(format!("copies-mode-{}-{}", std::process::id(), system.len() + 7 * user.len()));
        let paths = crate::config::load::Paths { system_dir: dir.join("system"), user_dir: dir.join("user"), project_dir: dir.join("project/.resolute") };
        for (layer, body) in [(&paths.system_dir, system), (&paths.user_dir, user)] {
            std::fs::create_dir_all(layer).unwrap();
            std::fs::write(layer.join("config.toml"), body).unwrap();
        }
        let config = crate::config::load(&paths).unwrap();
        let (_, policy) = configured_text_policy(&config).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        policy.mode_for(crate::storage::perms::Class::Data)
    }

    #[test]
    fn project_credential_values_are_withheld_from_session_text_copies() {
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down("project credential fixture", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = crate::storage::scratch::root().join(format!("credential-copy-{}", crate::session::live::new_id()));
        let project = root.join("project");
        std::fs::create_dir_all(project.join(".resolute")).unwrap();
        let layout = Layout::at(root.join("home"));
        std::fs::create_dir_all(layout.session("s_copy")).unwrap();
        std::fs::write(layout.config(), "").unwrap();
        std::fs::write(project.join(".env"), "SESSION_SALT=orchardglasspebble\n").unwrap();
        let meta = serde_json::json!({"session_id":"s_copy", "state":"created", "project_path":project,"model_id":"test/model","last_seq":0,"log_version":1});
        std::fs::write(layout.session_meta("s_copy"), meta.to_string()).unwrap();
        let (redactor, _) = session_text_policy(&layout, "s_copy").unwrap();
        let copy = json_lines(&redactor, "{\"content\":\"orchardglasspebble\"}");
        assert!(!copy.contains("orchardglasspebble") && copy.contains("REDACTED"), "{copy}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_or_broken_session_metadata_cannot_choose_the_daemons_policy() {
        let root = crate::storage::scratch::root().join(format!("copy-policy-failure-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(&root);
        std::fs::write(root.join("config.toml"), "").unwrap();
        let missing = session_text_policy(&layout, "s_copy");
        std::fs::create_dir_all(layout.session("s_copy")).unwrap();
        std::fs::write(layout.session_meta("s_copy"), "not session metadata").unwrap();
        let broken = session_text_policy(&layout, "s_copy");
        let project = root.join("project");
        std::fs::create_dir_all(project.join(".resolute")).unwrap();
        std::fs::write(project.join(".resolute/config.toml"), "").unwrap();
        std::fs::write(root.join("config.toml"), "[model]\napi_key = \"copy-private-phrase\"\n").unwrap();
        let meta = serde_json::json!({"session_id":"s_copy", "state":"created", "project_path": project, "model_id":"test/model", "last_seq":0,"log_version":1});
        std::fs::write(layout.session_meta("s_copy"), meta.to_string()).unwrap();
        let (redactor, _) = session_text_policy(&layout, "s_copy").expect("valid session policy");
        assert!(!redactor.redact("copy-private-phrase").0.contains("copy-private-phrase"));
        std::fs::remove_dir_all(&project).unwrap();
        let lost_project = session_text_policy(&layout, "s_copy");
        std::fs::remove_dir_all(root).unwrap();
        assert!(missing.is_err(), "missing metadata selected the daemon policy");
        assert!(broken.is_err(), "broken metadata selected the daemon policy");
        assert!(lost_project.is_err(), "a missing project selected the daemon policy");
    }

    #[test]
    fn a_session_name_falls_back_only_when_its_project_was_removed() {
        let root = crate::storage::scratch::root().join(format!("name-policy-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(&root);
        let phrase: String = ["name", "private", "phrase"].concat();
        std::fs::write(root.join("config.toml"), format!("[model]\napi_key = \"{phrase}\"\n")).unwrap();
        let missing = session_name_redactor(&layout, "s_name").is_none();
        std::fs::create_dir_all(layout.session("s_name")).unwrap();
        std::fs::write(layout.session_meta("s_name"), "not session metadata").unwrap();
        let broken = session_name_redactor(&layout, "s_name").is_none();
        let with_project = |project: &std::path::Path| {
            let meta = serde_json::json!({"session_id":"s_name", "state":"created", "project_path": project, "model_id":"test/model", "last_seq":0,"log_version":1});
            std::fs::write(layout.session_meta("s_name"), meta.to_string()).unwrap();
            session_name_redactor(&layout, "s_name").map(|redactor| redactor.redact(&phrase).0)
        };
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let present = with_project(&project);
        std::fs::remove_dir_all(&project).unwrap();
        let removed = with_project(&project);
        std::fs::write(&project, "a file where the project was").unwrap();
        let not_a_folder = with_project(&project);
        let relative = with_project(std::path::Path::new("project"));
        std::fs::remove_dir_all(root).unwrap();
        assert!(missing, "missing metadata chose a policy for a session name");
        assert!(broken, "broken metadata chose a policy for a session name");
        assert!(present.is_some_and(|said| !said.contains(&phrase)), "the control failed: a session with its project was not named under its own policy");
        assert!(removed.is_some_and(|said| !said.contains(&phrase)), "a session whose project was removed has no redaction for its name, or not the home one");
        assert!(not_a_folder.is_none(), "a project path that is no longer a folder chose the home policy for a session name");
        assert!(relative.is_none(), "a relative project path chose the home policy for a session name");
    }

    #[test]
    fn a_session_name_whose_folder_was_removed_inside_a_held_project_keeps_that_projects_redaction() {
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down("held project name policy fixture", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = crate::storage::scratch::root().join(format!("name-policy-held-{}", crate::session::live::new_id()));
        let parent = root.join("work");
        std::fs::create_dir_all(parent.join(".resolute")).unwrap();
        let parent = std::fs::canonicalize(&parent).unwrap();
        let layout = Layout::at(root.join("home"));
        std::fs::create_dir_all(layout.root()).unwrap();
        std::fs::write(layout.config(), "").unwrap();
        let in_env: String = ["held", "env", "secret", "value"].concat();
        std::fs::write(parent.join(".resolute/config.toml"), "").unwrap();
        std::fs::write(parent.join(".env"), format!("SERVICE_TOKEN={in_env}\n")).unwrap();
        crate::projects::identity::listed_as(layout.root(), &parent).unwrap();
        let scratch = parent.join("scratch");
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::create_dir_all(layout.session("s_held")).unwrap();
        let meta = serde_json::json!({"session_id":"s_held", "state":"created", "project_path": scratch, "model_id":"test/model", "last_seq":0,"log_version":1});
        std::fs::write(layout.session_meta("s_held"), meta.to_string()).unwrap();
        let said = format!("token {in_env} here");
        let named = || session_name_redactor(&layout, "s_held").map(|redactor| redactor.redact(&said).0);
        let present = named();
        std::fs::remove_dir_all(&scratch).unwrap();
        let removed = named();
        std::fs::remove_dir_all(&root).unwrap();
        let hidden = |words: &Option<String>| words.as_ref().is_some_and(|words| words.starts_with("token ") && !words.contains(&in_env));
        assert!(hidden(&present), "the control failed: the held project's own policy does not hide its credential while the folder is there: {present:?}");
        assert!(hidden(&removed), "a session whose folder was removed inside a held project is named under a narrower policy than its own: {removed:?}");
    }

    #[test]
    fn a_text_copy_takes_its_mode_from_the_system_configuration_only() {
        assert_eq!(data_mode_with("file_permissions = \"0640\"\n", ""), 0o640, "the system data mode was not used for a text copy");
        assert_ne!(data_mode_with("", "file_permissions = \"0640\"\n"), 0o640, "a user layer set the data mode every account's copies are written at");
    }
}

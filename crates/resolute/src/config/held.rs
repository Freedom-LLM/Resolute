use std::cell::RefCell;
use std::path::{Path, PathBuf};

thread_local! {
    static HELD: RefCell<Option<(PathBuf, super::Config)>> = const { RefCell::new(None) };
}

pub struct HeldForTheSession {
    previous: Option<(PathBuf, super::Config)>,
}

impl Drop for HeldForTheSession {
    fn drop(&mut self) {
        let previous = self.previous.take();
        HELD.with(|held| *held.borrow_mut() = previous);
    }
}

pub fn hold_for_this_session(project: &Path, config: super::Config) -> HeldForTheSession {
    let previous = HELD.with(|held| held.borrow_mut().replace((project.to_path_buf(), config)));
    HeldForTheSession { previous }
}

pub fn held_now() -> Option<(PathBuf, super::Config)> {
    HELD.with(|held| held.borrow().clone())
}

pub fn take_up_the_saved_table(project: &Path, name: &str) -> Result<bool, super::LoadError> {
    let fresh = super::load_for_cwd(project)?;
    Ok(HELD.with(|held| match held.borrow_mut().as_mut() {
        Some((holder, config)) if holder == project => {
            config.table.remove(name);
            if let Some(saved) = fresh.table.get(name) {
                config.table.insert(name.to_string(), saved.clone());
            }
            true
        }
        _ => false,
    }))
}

pub fn for_the_session(cwd: &Path) -> Result<super::Config, super::LoadError> {
    let held = HELD.with(|held| {
        held.borrow()
            .as_ref()
            .filter(|(project, _)| project == cwd)
            .map(|(_, config)| config.clone())
    });
    match held {
        Some(config) => Ok(config),
        None => super::load_for_cwd(cwd),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_table_is_taken_up_only_by_the_session_holding_that_project_and_only_that_table() {
        let dir = crate::storage::scratch::root().join(format!(
            "held-take-up-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".resolute")).unwrap();
        std::fs::write(
            dir.join(".resolute").join("config.toml"),
            "[limits]\ntool_wall_time_max_secs = 900\n[scan]\nanalyzers = [\"clippy\"]\n",
        )
        .unwrap();
        let started_with = crate::config::from_str_for_test("[limits]\ntool_wall_time_max_secs = 45\n");
        let _held = hold_for_this_session(&dir, started_with);
        let saved = |config: &crate::config::Config| {
            config.get("scan.analyzers").map(|e| format!("{:?}", e.node))
        };
        let wall = |config: &crate::config::Config| {
            config.get("limits.tool_wall_time_max_secs").and_then(|e| e.node.as_integer())
        };
        assert!(
            !take_up_the_saved_table(Path::new("/work/not-this-one"), "scan").unwrap_or(false),
            "a project this session does not hold replaced its configuration"
        );
        assert_eq!(saved(&for_the_session(&dir).unwrap()), None, "the control failed: the session started with the table");
        assert!(take_up_the_saved_table(&dir, "scan").expect("the configuration on disk loads"));
        let now = for_the_session(&dir).unwrap();
        assert!(saved(&now).is_some_and(|read| read.contains("clippy")), "the saved table was not taken up: {:?}", saved(&now));
        assert_eq!(
            wall(&now),
            Some(45),
            "taking up one saved table replaced the rest of what the session started with"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_session_reads_the_configuration_it_started_with_until_it_ends() {
        let project = Path::new("/work/held-probe");
        let started_with = crate::config::from_str_for_test("sandbox = false\n");
        {
            let _held = hold_for_this_session(project, started_with);
            let read = for_the_session(project).expect("the held configuration");
            assert_eq!(
                read.get("sandbox").and_then(|e| e.node.as_bool()),
                Some(false),
                "a tool read something other than what the session started with"
            );
            let elsewhere = for_the_session(Path::new("/work/some-other-project"));
            assert!(
                elsewhere.map(|c| c.get("sandbox").and_then(|e| e.node.as_bool()) != Some(false)).unwrap_or(true),
                "another project was handed this session's configuration"
            );
        }
        assert!(held_now().is_none(), "the session's configuration outlived it");
    }

    #[test]
    fn a_configuration_edited_mid_session_does_not_reach_a_tool_until_the_next_one() {
        let project = crate::storage::scratch::root().join(format!(
            "held-edit-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(project.join(".resolute")).unwrap();
        let edited = project.join(".resolute").join("config.toml");
        std::fs::write(&edited, "[limits]\ntool_wall_time_max_secs = 450\n").unwrap();
        let fresh = crate::sandbox::kill::configured_daemon_max(&project);
        {
            let _held = hold_for_this_session(
                &project,
                crate::config::from_str_for_test("[limits]\ntool_wall_time_max_secs = 45\n"),
            );
            assert_eq!(
                crate::sandbox::kill::configured_daemon_max(&project),
                std::time::Duration::from_secs(45),
                "a tool read the file on disk instead of what the session started with"
            );
        }
        let _ = std::fs::remove_dir_all(&project);
        assert_eq!(fresh, std::time::Duration::from_secs(450), "the control never read the file");
    }
}

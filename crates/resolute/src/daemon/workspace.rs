use crate::refusal::Refusal;

pub struct Checked {
    pub path: String,
    pub writable: bool,
}

fn probed(path: std::path::PathBuf, readonly: bool) -> Checked {
    Checked {
        path: path.display().to_string(),
        writable: !readonly && writable_here(&path),
    }
}

pub const SESSIONS_FOLDER: &str = "Resolute Sessions";

fn the_user_home() -> Result<std::path::PathBuf, String> {
    std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .filter(|home| home.is_absolute())
        .ok_or_else(|| "HOME is unset, so a session with no project has no folder. Start it in a project.".to_string())
}

pub(crate) fn a_folder_for_a_session_with_no_project() -> Result<std::path::PathBuf, String> {
    a_folder_for_a_session_with_no_project_in(&the_user_home()?)
}

pub(crate) fn is_a_folder_for_a_session_with_no_project(path: &str) -> bool {
    the_user_home().is_ok_and(|home| is_under_the_sessions_folder_of(&home, std::path::Path::new(path)))
}

fn is_under_the_sessions_folder_of(user_home: &std::path::Path, path: &std::path::Path) -> bool {
    let folder = user_home.join(SESSIONS_FOLDER);
    let canonical = std::fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone());
    path.parent().is_some_and(|parent| parent == folder || parent == canonical)
}

fn a_folder_for_a_session_with_no_project_in(user_home: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let parent = user_home.join(SESSIONS_FOLDER);
    std::fs::create_dir_all(&parent).map_err(|err| format!("{} could not be created: {err}", parent.display()))?;
    let stamp = crate::events::clock::now_iso8601().replace('T', " ").replace(':', "-").replace('Z', "");
    for attempt in 0..100u32 {
        let name = if attempt == 0 { stamp.clone() } else { format!("{stamp} {attempt}") };
        let folder = parent.join(name);
        match std::fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(format!("{} could not be created: {err}", folder.display())),
        }
    }
    Err(format!("{} holds a hundred folders made this second; start the session again.", parent.display()))
}

pub(crate) fn resolved(project_path: &str) -> Result<(std::path::PathBuf, bool), Refusal> {
    let asked = project_path.trim();
    if asked.is_empty() {
        return Err(Refusal::of_the_caller(
            "A session runs in a directory. Give the path to the one it works in.",
        ));
    }
    let path = crate::config::load::expand_home(asked);
    let held = match std::fs::metadata(&path) {
        Ok(held) => held,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(Refusal::of_the_caller(format!(
                "{asked} is not a directory."
            )));
        }
        Err(err) => {
            return Err(Refusal::of_the_caller(format!(
                "{asked} cannot be read, so whether it is a directory is not known: {err}"
            )));
        }
    };
    if !held.is_dir() {
        return Err(Refusal::of_the_caller(format!(
            "{asked} is not a directory."
        )));
    }
    if let Err(err) = std::fs::read_dir(&path) {
        return Err(Refusal::of_the_caller(format!(
            "{asked} is a directory and cannot be listed, so a session in it could read \
             nothing: {err}"
        )));
    }
    let path = std::fs::canonicalize(&path).map_err(|err| {
        Refusal::of_the_caller(format!(
            "{asked} is a directory, and where it leads could not be resolved, so no session \
             was started in it: {err}"
        ))
    })?;
    Ok((path, held.permissions().readonly()))
}

pub fn check_for_session(home: &std::path::Path, project_path: &str) -> Result<Checked, Refusal> {
    let sandboxed = the_sandbox_is_on(home)?;
    not_a_protected_place(home, &crate::config::load::expand_home(project_path.trim()), sandboxed)?;
    let (path, readonly) = resolved(project_path)?;
    not_a_protected_place(home, &path, sandboxed)?;
    keeps_no_resolute_data(home, &path)?;
    Ok(probed(path, readonly))
}

fn the_sandbox_is_on(home: &std::path::Path) -> Result<bool, Refusal> {
    let config = crate::config::load_for_the_daemon(home).map_err(|why| Refusal::of_the_daemon(why.to_string()))?;
    Ok(crate::sandbox::enabled_in_config(&config))
}

fn not_a_protected_place(home: &std::path::Path, path: &std::path::Path, sandboxed: bool) -> Result<(), Refusal> {
    let place = crate::sandbox::spawn::resolved_home_path(path);
    let one_agents_own = crate::agents::identity::own_folder(&crate::storage::Layout::at(home), "agent");
    let agents_own = one_agents_own.parent().map(crate::sandbox::spawn::resolved_home_path);
    if agents_own.is_some_and(|agents_own| place.starts_with(&agents_own) && place != agents_own) {
        return Ok(());
    }
    let refused = if sandboxed { crate::sandbox::protected::protected_place_in_a_project(path) } else { crate::sandbox::protected::protected_credential_place(path) };
    match refused {
        Some(why) => Err(Refusal::of_the_caller(format!("{why} A session is not started there. Start Resolute in the folder the work lives in."))),
        None => Ok(()),
    }
}

pub(crate) fn check_for_a_grant(home: &std::path::Path, project_path: &str) -> Result<(), Refusal> {
    match resolved(project_path) {
        Ok((path, _)) => keeps_no_resolute_data(home, &path),
        Err(_) => Ok(()),
    }
}

fn keeps_no_resolute_data(home: &std::path::Path, path: &std::path::Path) -> Result<(), Refusal> {
    if the_sandbox_is_on(home)? {
        let keeps_its_data = |path: &std::path::Path, why: &std::io::Error| Refusal::of_the_caller(format!(
            "Resolute keeps its own data inside {}, so a session started there could read and change it. \
             Protected data includes relocated trusted store folders. {why} \
             Start Resolute in the folder the work lives in, for example `mkdir -p ~/my-project && cd ~/my-project`.",
            path.display()
        ));
        crate::sandbox::spawn::check_project_home(path, Some(home))
            .map_err(|why| keeps_its_data(path, &why))?;
        let project = crate::sandbox::spawn::checked_session_project(path)
            .map_err(|why| Refusal::of_the_caller(format!(
                "This directory cannot be a confined session's project: {why} Start Resolute in the folder the work lives in."
            )))?;
        crate::sandbox::spawn::check_project_home(&project.path, Some(home)).map_err(|why| keeps_its_data(&project.path, &why))?;
    }
    Ok(())
}

fn writable_here(path: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(held) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false };
    // SAFETY: held is a live, terminated C string and the flags only query access.
    unsafe { libc::faccessat(libc::AT_FDCWD, held.as_ptr(), libc::W_OK, libc::AT_EACCESS) == 0 }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_session_with_no_project_gets_a_folder_of_its_own_under_resolute_sessions() {
        let home = crate::storage::scratch::root().join(format!("resolute-sessions-folder-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let first = super::a_folder_for_a_session_with_no_project_in(&home).unwrap();
        let second = super::a_folder_for_a_session_with_no_project_in(&home).unwrap();
        let parent = home.join(super::SESSIONS_FOLDER);
        assert_eq!(first.parent(), Some(parent.as_path()));
        assert_eq!(second.parent(), Some(parent.as_path()));
        assert_ne!(first, second, "two sessions started in the same second share a folder");
        assert!(first.is_dir() && second.is_dir());
        let name = first.file_name().unwrap().to_string_lossy().to_string();
        assert!(!name.contains(':') && !name.contains('T') && !name.contains('Z'), "{name}");
        assert!(super::resolved(&first.to_string_lossy()).is_ok());
        assert!(super::is_under_the_sessions_folder_of(&home, &first), "a session folder is listed as a project");
        assert!(!super::is_under_the_sessions_folder_of(&home, &home.join("work")), "the control failed: a project is taken for a session folder");
        assert!(!super::is_under_the_sessions_folder_of(&home, &parent), "the sessions folder itself is taken for a session's folder");
        let linked = home.join("linked-home");
        std::os::unix::fs::symlink(&home, &linked).unwrap();
        let through_the_link = super::a_folder_for_a_session_with_no_project_in(&linked).unwrap();
        let logged = std::fs::canonicalize(&through_the_link).unwrap();
        assert!(super::is_under_the_sessions_folder_of(&linked, &logged), "a session folder reached through a linked home is listed as a project");
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_workspace_written_with_a_tilde_is_the_directory_under_home() {
        let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from).filter(|home| home.is_dir()) else {
            crate::enforcement::stood_down("a home directory", Some("HOME is unset or not a directory"), "a run with HOME set");
            return;
        };
        let checked = super::resolved("~/").map(|(path, _)| path.display().to_string()).map_err(|refusal| refusal.told());
        assert_eq!(
            checked,
            Ok(std::fs::canonicalize(&home).unwrap().display().to_string()),
            "the page saved `~/` as the workspace and the check could not find it"
        );
    }

    #[test]
    fn with_the_operators_home_unknown_a_session_starts_in_a_plain_folder_and_not_at_a_credential_folder() {
        let dir = crate::storage::scratch::root().join(format!("unknown-home-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (home, project, keys) = (dir.join("home"), dir.join("project"), dir.join("account").join(".ssh"));
        for folder in [&home, &project, &keys] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let unknown = crate::sandbox::protected::the_operators_home_is_unknown_here();
        let grant_refused = crate::sandbox::protected::protected_place(&project).is_some();
        let plain = super::check_for_session(&home, &project.display().to_string()).map(|_| ()).map_err(|refusal| refusal.told());
        let at_keys = super::check_for_session(&home, &keys.display().to_string()).map(|_| ()).map_err(|refusal| refusal.told());
        drop(unknown);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(grant_refused, "the control failed: with the home unknown a grant of a plain folder was not refused, so the home is not unknown here");
        assert_eq!(plain, Ok(()), "with the operator's home unknown no session starts, even in a plain folder");
        assert!(at_keys.as_ref().is_err_and(|why| why.contains("protected credential")), "with the operator's home unknown a session started at a .ssh folder: {at_keys:?}");
    }

    #[test]
    fn checking_a_directory_never_writes_through_a_link_planted_in_it() {
        let dir = crate::storage::scratch::root().join(format!(
            "write-probe-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("shared")).unwrap();
        let kept = dir.join("kept.txt");
        std::fs::write(&kept, "the operator's file").unwrap();
        std::os::unix::fs::symlink(&kept, dir.join("shared").join(format!(".resolute-write-probe-{}", std::process::id()))).unwrap();

        let writable = super::writable_here(&dir.join("shared"));
        let after = std::fs::read_to_string(&kept).unwrap_or_default();
        let left: Vec<String> = std::fs::read_dir(dir.join("shared"))
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .collect();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(writable, "the control: a directory the daemon can write was called not writable");
        assert_eq!(after, "the operator's file", "checking a directory truncated the file a link in it points to");
        assert_eq!(left.len(), 1, "the probe left a file behind: {left:?}");
    }
}

use std::path::{Path, PathBuf};

#[cfg(test)]
thread_local! {
    static THE_OPERATORS_HOME_IS_UNKNOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) struct OperatorsHomeUnknownHere(());

#[cfg(test)]
pub(crate) fn the_operators_home_is_unknown_here() -> OperatorsHomeUnknownHere {
    THE_OPERATORS_HOME_IS_UNKNOWN.with(|unknown| unknown.set(true));
    OperatorsHomeUnknownHere(())
}

#[cfg(test)]
impl Drop for OperatorsHomeUnknownHere {
    fn drop(&mut self) {
        THE_OPERATORS_HOME_IS_UNKNOWN.with(|unknown| unknown.set(false));
    }
}

pub(crate) fn operator_home() -> Option<PathBuf> {
    #[cfg(test)]
    if THE_OPERATORS_HOME_IS_UNKNOWN.with(std::cell::Cell::get) {
        return None;
    }
    // SAFETY: getuid reads the process identity without pointers.
    let uid = unsafe { libc::getuid() };
    crate::setup::credentials::the_home_of(uid)
        .filter(|home| home.parent().is_some())
        .map(|home| super::spawn::resolved_home_path(&home))
}

fn credential_name(path: &Path) -> bool {
    crate::projects::credentials::credential_name(path) || a_key_file_by_its_ending(path)
}

fn a_key_file_by_its_ending(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
        let lower = name.to_ascii_lowercase();
        [".key", ".p12", ".pfx", ".pem"].iter().any(|ending| lower.ends_with(ending))
    })
}

pub(crate) fn project_credential_file(path: &Path, project: &Path) -> bool {
    credential_name(path)
        && path.parent().is_some_and(|parent| parent.starts_with(project) && protected_place_in_a_project(parent).is_none())
        && match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata.is_file(),
            Err(why) => why.kind() == std::io::ErrorKind::NotFound,
        }
}

const CREDENTIAL_FOLDERS: &[&str] = &[".ssh", ".gnupg", ".aws", ".azure", ".kube", ".docker", ".password-store", ".mozilla", ".librewolf", ".thunderbird", ".pki"];

const CREDENTIAL_CONFIG_FOLDERS: &[&str] = &["chromium", "google-chrome", "google-chrome-beta", "google-chrome-unstable", "BraveSoftware", "microsoft-edge", "microsoft-edge-beta", "microsoft-edge-dev", "vivaldi", "vivaldi-snapshot", "opera", "opera-beta", "opera-developer", "mozilla", "gcloud", "gh"];

const BROWSER_PROFILE_LAYOUTS: &[&str] = &["snap/chromium/common/chromium"];

const KEYRINGS: &[&str] = &[".local/share/keyrings", ".local/share/kwalletd"];

fn a_config_folder(folder: &Path) -> bool {
    folder.file_name().is_some_and(|name| name == ".config")
        || folder.file_name().is_some_and(|name| name == "config") && folder.parent().and_then(Path::parent).is_some_and(|apps| apps.ends_with(".var/app"))
}

fn credential_directory(path: &Path) -> bool {
    let in_a_config_folder = path.parent().is_some_and(a_config_folder);
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| CREDENTIAL_FOLDERS.contains(&name) || (in_a_config_folder && CREDENTIAL_CONFIG_FOLDERS.contains(&name)))
        || KEYRINGS.iter().any(|keyring| path.ends_with(keyring))
        || BROWSER_PROFILE_LAYOUTS.iter().any(|profile| path.ends_with(profile))
}

fn a_socket(path: &Path, socket: &Path) -> String {
    if !path.is_dir() {
        return format!("Socket `{}` cannot be granted because a confined command could drive whatever listens there. The operator must copy the non-secret data the work needs into a regular file in the project.", path.display());
    }
    format!("Folder `{}` cannot be granted because it holds the socket `{}`, and a confined command could drive whatever listens there. The operator must choose a narrower folder without sockets or place the needed files in the project.", path.display(), socket.display())
}

fn blocked(path: &Path, protected: &Path) -> String {
    if !path.is_dir() {
        return format!("File `{}` cannot be granted because it contains protected credential or private data at `{}`. The operator must copy the non-secret part the work needs into the project.", path.display(), protected.display());
    }
    format!("Folder `{}` cannot be granted because it includes protected credential or private data at `{}`. The operator must choose a narrower folder without protected data or place the needed non-secret files in the project.", path.display(), protected.display())
}

pub(crate) fn a_sessions_own_attachment(place: &Path, own_attachments: &Path, tool: &str) -> Option<String> {
    place.starts_with(own_attachments).then(|| format!(
        "`{}` is a file attached to this session, not credential or private data. It is kept in the Resolute home, where \
         Read and Grep open it and Convert takes it as its source, and {tool} does not reach it there. To work on it in \
         place, Read it and Write a copy into the working folder.",
        place.display()
    ))
}

pub(crate) fn grant_refusal(path: &Path) -> Option<String> {
    protected_place(path).or_else(|| protected_inside(path))
}

pub(crate) fn protected_place(path: &Path) -> Option<String> {
    let Some(home) = operator_home() else {
        return Some(format!("Folder `{}` cannot be granted because the operator's home is unknown. The operator must repair this account's home in the password database before approving folders.", path.display()));
    };
    protected_place_around(path, Some(home))
}

pub(crate) fn protected_place_in_a_project(path: &Path) -> Option<String> {
    protected_place_around(path, operator_home())
}

const SYSTEM_ROOTS: &[&str] = &["/proc", "/sys", "/dev", "/run", "/etc/shadow", "/etc/gshadow", "/etc/ssh"];

pub(crate) fn protected_credential_place(path: &Path) -> Option<String> {
    if credential_name(path) || credential_directory(path) { return Some(blocked(path, path)); }
    let source = super::spawn::resolved_home_path(path);
    if let Some(protected) = source.ancestors().find(|ancestor| credential_name(ancestor) || credential_directory(ancestor)) {
        return Some(blocked(path, protected));
    }
    SYSTEM_ROOTS.iter().map(|root| super::spawn::resolved_home_path(Path::new(root))).find(|root| source.starts_with(root) || root.starts_with(&source)).map(|root| blocked(path, &root))
}

fn protected_place_around(path: &Path, home: Option<PathBuf>) -> Option<String> {
    if let Some(refused) = protected_credential_place(path) { return Some(refused); }
    let source = super::spawn::resolved_home_path(path);
    if source.parent().is_none() || super::spawn::would_show_resolute_home(&source) {
        return Some(blocked(path, &source));
    }
    let mut homes: Vec<PathBuf> = home.into_iter().collect();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute()) {
        homes.push(super::spawn::resolved_home_path(&home));
    }
    let mut roots = crate::install::tools::reserve_roots();
    roots.extend(SYSTEM_ROOTS.iter().map(PathBuf::from));
    if let Some(agent) = std::env::var_os("SSH_AUTH_SOCK").map(PathBuf::from).filter(|socket| socket.is_absolute()).and_then(|socket| socket.parent().map(Path::to_path_buf)) {
        roots.push(agent);
    }
    for home in homes {
        roots.extend(CREDENTIAL_FOLDERS.iter().chain(&[".resolute", ".netrc", ".git-credentials", ".npmrc", ".pypirc"]).map(|part| home.join(part)));
        roots.extend(KEYRINGS.iter().map(|keyring| home.join(keyring)));
        roots.extend(BROWSER_PROFILE_LAYOUTS.iter().map(|profile| home.join(profile)));
        let mut configs = vec![home.join(".config")];
        if let Some(config) = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|path| path.is_absolute()) { configs.push(config); }
        for config in configs {
            roots.extend(CREDENTIAL_CONFIG_FOLDERS.iter().map(|part| config.join(part)));
        }
    }
    for root in roots {
        let root = super::spawn::resolved_home_path(&root);
        if source.starts_with(&root) || root.starts_with(&source) { return Some(blocked(path, &root)); }
    }
    let unchecked = |why: String| format!("Folder `{}` could not be checked for protected credential files: {why}. The operator must repair its permissions or choose a narrower readable folder.", path.display());
    match std::fs::symlink_metadata(&source) {
        Ok(_) if credential_name(&source) || credential_directory(&source) => Some(blocked(path, &source)),
        Ok(metadata) if std::os::unix::fs::FileTypeExt::is_socket(&metadata.file_type()) => Some(a_socket(path, &source)),
        Ok(_) => None,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => None,
        Err(why) => Some(unchecked(why.to_string())),
    }
}

pub(crate) fn protected_inside(path: &Path) -> Option<String> {
    let source = super::spawn::resolved_home_path(path);
    let unchecked = |why: String| format!("Folder `{}` could not be checked for protected credential files: {why}. The operator must repair its permissions or choose a narrower readable folder.", path.display());
    let metadata = match std::fs::symlink_metadata(&source) {
        Ok(metadata) => metadata,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return None,
        Err(why) => return Some(unchecked(why.to_string())),
    };
    if !metadata.is_dir() { return None; }
    let top = match crate::storage::listing::HeldFolder::opened_at(&source) {
        Ok(top) => top,
        Err(why) => return Some(unchecked(why.to_string())),
    };
    let mut pending: Vec<(PathBuf, std::rc::Rc<crate::storage::listing::HeldFolder>, Option<std::ffi::OsString>)> = vec![(source, std::rc::Rc::new(top), None)];
    let mut seen = std::collections::BTreeSet::new();
    let mut remaining = 8192usize;
    while let Some((directory, parent, inside)) = pending.pop() {
        let folder = match inside {
            None => parent,
            Some(name) => match parent.opened_inside(&name) {
                Ok(opened) => std::rc::Rc::new(opened),
                Err(why) => return Some(unchecked(why.to_string())),
            },
        };
        match folder.device_and_inode() {
            Ok(identity) if !seen.insert(identity) => continue,
            Ok(_) => {}
            Err(why) => return Some(unchecked(why.to_string())),
        }
        let names = match folder.names_listed() {
            Ok(names) => names,
            Err(why) => return Some(unchecked(why.to_string())),
        };
        for name in names {
            let name = match name {
                Ok(name) => name,
                Err(why) => return Some(unchecked(why.to_string())),
            };
            if remaining == 0 { return Some(unchecked("the folder has too many entries to check in one approval".into())); }
            remaining -= 1;
            let entry_path = directory.join(&name);
            if credential_name(&entry_path) || credential_directory(&entry_path) { return Some(blocked(path, &entry_path)); }
            let kind = match folder.kind_of_entry(&name) {
                Ok(kind) => kind,
                Err(why) => return Some(unchecked(why.to_string())),
            };
            if std::os::unix::fs::FileTypeExt::is_socket(&kind) { return Some(a_socket(path, &entry_path)); }
            if kind.is_dir() { pending.push((entry_path, folder.clone(), Some(name))); }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = crate::storage::scratch::root().join(format!("protected-wording-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    use super::*;

    fn a_cli_login_folder_is_refused_with_the_home_unknown(tool: &str, holds: &str) {
        let fixture = Fixture::new();
        let login = fixture.0.join(".config").join(tool);
        std::fs::create_dir_all(&login).unwrap();
        std::fs::write(login.join(holds), "private").unwrap();
        let other = fixture.0.join(".config").join("an-editor");
        std::fs::create_dir_all(&other).unwrap();
        let elsewhere = fixture.0.join("work").join(tool);
        std::fs::create_dir_all(&elsewhere).unwrap();
        let home_covers_it = std::env::var_os("HOME").map(PathBuf::from).is_some_and(|home| fixture.0.starts_with(super::super::spawn::resolved_home_path(&home)));
        assert!(!home_covers_it, "the control failed: the fixture lies under $HOME, so the home-derived roots would protect it and the name check is not measured");
        assert_eq!(protected_place_around(&other, None), None, "the control failed: an ordinary folder under .config is refused, so the row cannot tell the login folder apart");
        assert_eq!(protected_place_around(&elsewhere, None), None, "a project folder that is only named `{tool}` is refused although it is not under .config");
        let folder = protected_place_around(&login, None);
        let inside = protected_place_around(&login.join(holds), None);
        assert!(folder.as_deref().is_some_and(|said| said.contains("protected credential")), "with the operator's home unknown, `.config/{tool}` in a project is grantable: {folder:?}");
        assert!(inside.as_deref().is_some_and(|said| said.contains("protected credential")), "with the operator's home unknown, `.config/{tool}/{holds}` in a project is grantable: {inside:?}");
    }

    #[test]
    fn the_github_cli_login_folder_is_protected_with_the_home_unknown() {
        a_cli_login_folder_is_refused_with_the_home_unknown("gh", "hosts.yml");
    }

    #[test]
    fn the_gcloud_login_folder_is_protected_with_the_home_unknown() {
        a_cli_login_folder_is_refused_with_the_home_unknown("gcloud", "access_tokens.db");
    }

    #[test]
    fn a_browser_profile_or_keyring_inside_a_granted_folder_is_refused_wherever_it_lies() {
        let fixture = Fixture::new();
        let home_covers_it = std::env::var_os("HOME").map(PathBuf::from).is_some_and(|home| fixture.0.starts_with(super::super::spawn::resolved_home_path(&home)));
        assert!(!home_covers_it, "the control failed: the fixture lies under $HOME, so the home-derived roots would protect it and the name check is not measured");
        let granted = |name: &str, holds: &str| {
            let folder = fixture.0.join(name);
            let file = folder.join(holds);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "private").unwrap();
            (grant_refusal(&folder), grant_refusal(&file))
        };
        let (control, control_file) = granted("control", "notes/mozilla.txt");
        let (editor, _) = granted("editor", ".config/an-editor/settings.json");
        let (notes, _) = granted("mozilla-notes", ".config/mozilla-notes.txt");
        let (flatpak_editor, _) = granted("flatpak-editor", ".var/app/org.example.Editor/config/an-editor/settings.json");
        let (bare_config, _) = granted("bare-config", "config/chromium/notes.txt");
        assert_eq!((control, control_file, editor, notes, flatpak_editor, bare_config), (None, None, None, None, None, None), "the control failed: a folder holding no profile or keyring was refused");
        let mut granted_anyway = Vec::new();
        for (name, holds) in [
            ("firefox-backup", "data/.mozilla/firefox/p.default/cookies.sqlite"),
            ("librewolf-copy", ".librewolf/x.default/places.sqlite"),
            ("keyring-copy", "old/.local/share/keyrings/default"),
            ("chromium-copy", ".config/chromium/Default/History"),
            ("chrome-beta-copy", ".config/google-chrome-beta/Default/Bookmarks"),
            ("brave-copy", ".config/BraveSoftware/Brave-Browser/Default/History"),
            ("firefox-xdg-copy", ".config/mozilla/firefox/p/cookies.sqlite"),
            ("nss-copy", ".pki/nssdb/key4.db"),
            ("thunderbird-copy", ".thunderbird/x.default/cookies.sqlite"),
            ("kwallet-copy", ".local/share/kwalletd/kdewallet.kwl"),
            ("flatpak-chromium-copy", ".var/app/org.chromium.Chromium/config/chromium/Default/History"),
        ] {
            let (folder, file) = granted(name, holds);
            if !folder.as_deref().is_some_and(|said| said.contains("protected credential")) || !file.as_deref().is_some_and(|said| said.contains("protected credential")) {
                granted_anyway.push(format!("{name}/{holds}: folder {folder:?}, file {file:?}"));
            }
        }
        assert!(granted_anyway.is_empty(), "a browser profile or keyring outside the operator's home was grantable: {granted_anyway:#?}");
    }

    #[test]
    fn browser_channel_and_snap_profiles_are_protected_at_folder_level() {
        if let Some(why) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("browser channel and snap profile grants", Some(&why), "this filtered gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let fixture = Fixture::new();
        for relative in [
            "snap/chromium/common/project-notes",
            "snap/chromium/common/chromium-notes",
            "chromium/common/chromium",
            "project/opera-beta",
            ".config/opera-beta-notes",
        ] {
            let control = fixture.0.join(relative);
            std::fs::create_dir_all(&control).unwrap();
            assert_eq!(protected_credential_place(&control), None, "ordinary-folder control: {relative}");
            assert_eq!(grant_refusal(&control), None, "ordinary-folder control: {relative}");
        }
        let mut grantable = Vec::new();
        for (index, relative) in [
            "snap/chromium/common/chromium",
            "snap/firefox/common/.mozilla/firefox",
            ".config/opera-beta",
            ".config/opera-developer",
            ".config/vivaldi-snapshot",
            ".config/microsoft-edge-beta",
            ".config/microsoft-edge-dev",
            ".var/app/org.example.Browser/config/microsoft-edge-beta",
        ].into_iter().enumerate() {
            let ancestor = fixture.0.join(format!("case-{index}"));
            let profile = ancestor.join(relative);
            let history = profile.join("Default/History");
            std::fs::create_dir_all(history.parent().unwrap()).unwrap();
            std::fs::write(&history, "private browsing history").unwrap();
            if protected_credential_place(&profile).is_none() { grantable.push(format!("profile folder: {relative}")); }
            if protected_credential_place(&history).is_none() { grantable.push(format!("profile content: {relative}")); }
            if grant_refusal(&ancestor).is_none() { grantable.push(format!("profile ancestor: {relative}")); }
        }
        assert!(grantable.is_empty(), "browser profiles were grantable: {grantable:#?}");
        eprintln!("measured browser channel and snap profile refusals with an ordinary-folder control in {:?}", measured.elapsed());
    }

    #[test]
    fn protected_refusals_name_files_and_preserve_folder_repairs() {
        let fixture = Fixture::new();
        let file = fixture.0.join("credentials.json");
        std::fs::write(&file, "private").unwrap();
        let folder = blocked(&fixture.0, &file);
        assert_eq!(folder, format!("Folder `{}` cannot be granted because it includes protected credential or private data at `{}`. The operator must choose a narrower folder without protected data or place the needed non-secret files in the project.", fixture.0.display(), file.display()));
        let refusal = blocked(&file, &file);
        assert!(refusal.starts_with(&format!("File `{}`", file.display())), "{refusal}");
        assert!(refusal.contains("operator") && refusal.contains("copy the non-secret part") && refusal.contains("into the project"), "{refusal}");
        assert!(!refusal.contains("narrower folder"), "{refusal}");
    }

    #[test]
    fn socket_refusals_name_sockets_and_preserve_folder_repairs() {
        let fixture = Fixture::new();
        let socket = fixture.0.join("service");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let folder = a_socket(&fixture.0, &socket);
        assert_eq!(folder, format!("Folder `{}` cannot be granted because it holds the socket `{}`, and a confined command could drive whatever listens there. The operator must choose a narrower folder without sockets or place the needed files in the project.", fixture.0.display(), socket.display()));
        let refusal = a_socket(&socket, &socket);
        assert!(refusal.starts_with(&format!("Socket `{}`", socket.display())), "{refusal}");
        assert!(refusal.contains("operator") && refusal.contains("non-secret data") && refusal.contains("regular file in the project"), "{refusal}");
        assert!(!refusal.contains("narrower folder"), "{refusal}");
    }
}

#[cfg(test)]
mod a_key_file_named_as_a_sample_is_still_a_key_file {
    use super::*;

    #[test]
    fn a_sample_example_or_template_key_file_outside_a_project_is_protected() {
        let outside = crate::storage::scratch::root().join(format!("sample-keys-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&outside).unwrap();
        for name in ["sample.pem", "example.pem", "template.pem", "server-sample.key", "example.p12", "template.pfx"] {
            std::fs::write(outside.join(name), "fixture").unwrap();
            assert!(protected_credential_place(&outside.join(name)).is_some(), "a key file named as a sample stayed readable outside a project: {name}");
        }
        for name in ["sample.txt", "example.env.md", "notes.txt"] {
            std::fs::write(outside.join(name), "fixture").unwrap();
            assert!(protected_credential_place(&outside.join(name)).is_none(), "the control failed: an ordinary file was protected: {name}");
        }
        assert!(protected_credential_place(&outside.join("private.pem")).is_some(), "the control failed: a plain key file is not protected");
        assert!(!crate::projects::credentials::credential_name(&outside.join(".env.example")), "the control failed: the project sample rule changed");
        let _ = std::fs::remove_dir_all(&outside);
    }
}

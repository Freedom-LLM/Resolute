use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::daemon::log::DaemonLog;

pub const DATA_DEFAULT: u32 = 0o600;
pub const SHAREABLE: u32 = 0o644;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Private,
    Data,
    Shareable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    data: u32,
}

impl Policy {
    pub fn new(data: u32) -> Self {
        Policy { data }
    }

    pub fn configured_in(config: &crate::config::Config) -> Self {
        Policy::from_config(config.get("file_permissions").and_then(|entry| entry.node.as_str())).unwrap_or_default()
    }

    pub fn configured_for_operator() -> Self {
        crate::cli::display_redaction::display_configuration().as_ref().map(Self::configured_in).unwrap_or_default()
    }

    pub fn from_config(value: Option<&str>) -> Result<Self, String> {
        let Some(raw) = value else {
            return Ok(Policy::new(DATA_DEFAULT));
        };

        let mode = u32::from_str_radix(raw.trim_start_matches("0o"), 8)
            .map_err(|_| format!("'file_permissions = \"{raw}\"' is not an octal mode."))?;

        if mode & 0o007 != 0 {
            return Err(format!(
                "'file_permissions = \"{raw}\"' would make data files world-accessible. \
                 The daemon never does that. Use 0600 or 0640."
            ));
        }
        if mode & 0o020 != 0 {
            return Err(format!(
                "'file_permissions = \"{raw}\"' would let anyone in the data group change data files. \
                 The daemon never does that. Use 0600 or 0640."
            ));
        }
        Ok(Policy::new(mode))
    }

    pub fn mode_for(&self, class: Class) -> u32 {
        match class {
            Class::Private => crate::config::edit::SECRET_MODE,
            Class::Data => self.data,
            Class::Shareable => SHAREABLE,
        }
    }
}

impl Default for Policy {
    fn default() -> Self {
        Policy::new(DATA_DEFAULT)
    }
}

pub fn class_for_a_configuration(_path: &Path) -> Class {
    Class::Private
}

fn files_under(dir: &Path, depth: usize, out: &mut Vec<std::path::PathBuf>, unlisted: &mut Vec<String>) {
    let listing = match std::fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
        Err(err) => {
            unlisted.push(format!("{} could not be listed ({err})", dir.display()));
            return;
        }
    };
    for entry in listing {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                unlisted.push(format!("an entry of {} could not be read ({err})", dir.display()));
                continue;
            }
        };
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() && depth > 0 => files_under(&path, depth - 1, out, unlisted),
            Ok(kind) if kind.is_file() => out.push(path),
            Ok(_) => {}
            Err(err) => unlisted.push(format!("what {} is could not be told ({err})", path.display())),
        }
    }
}

fn session_data(layout: &crate::storage::Layout, unlisted: &mut Vec<String>) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let sessions = layout.sessions();
    let listing = match std::fs::read_dir(&sessions) {
        Ok(listing) => listing,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return out,
        Err(err) => {
            unlisted.push(format!("{} could not be listed ({err})", sessions.display()));
            return out;
        }
    };
    for entry in listing {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                unlisted.push(format!("an entry of {} could not be read ({err})", sessions.display()));
                continue;
            }
        };
        let id = entry.file_name().to_string_lossy().to_string();
        out.push(layout.session_events(&id));
        out.push(layout.session_meta(&id));
        files_under(&layout.session_cache(&id), 2, &mut out, unlisted);
    }
    out
}

pub fn sweep(
    layout: &crate::storage::Layout,
    policy: Policy,
    log: &DaemonLog,
) -> Vec<(String, Outcome)> {
    let mut unlisted = Vec::new();
    let mut data = vec![
        layout.daemon_log(),
        layout.prompts_db(),
        layout.socket(),
    ];
    data.extend(session_data(layout, &mut unlisted));
    files_under(&layout.memory(), 4, &mut data, &mut unlisted);
    files_under(&layout.canaries(), 3, &mut data, &mut unlisted);
    for said in &unlisted {
        log.warn(&format!(
            "{said}, so the files under it were not checked for permissions other accounts \
             could read through. Make it readable by this account so the next sweep can."
        ));
    }
    let held = [
        (layout.config(), Class::Private),
        (layout.secrets(), Class::Private),
        (crate::daemon::credentials::password_path(layout.root()), Class::Private),
        (crate::daemon::devices::book_path(layout.root()), Class::Private),
        (layout.root().join("device_keys.json"), Class::Private),
        (layout.root().join(crate::events::chain::KEY_FILE), Class::Private),
        (crate::daemon::dashboard_tls::key_path(layout.root()), Class::Private),
    ];

    data.iter()
        .map(|p| (p, Class::Data))
        .chain(held.iter().map(|(p, class)| (p, *class)))
        .filter_map(|(path, class)| match enforce(path, class, policy, log) {
            Outcome::Tightened { from, to } => {
                Some((path.display().to_string(), Outcome::Tightened { from, to }))
            }
            Outcome::Unchanged { at, why } => {
                Some((path.display().to_string(), Outcome::Unchanged { at, why }))
            }
            _ => None,
        })
        .chain(unlisted.into_iter().map(|said| {
            (said.clone(), Outcome::Unchanged { at: 0, why: said })
        }))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    AlreadyTight,
    Tightened { from: u32, to: u32 },
    Missing,
    Unchanged { at: u32, why: String },
}

pub fn enforce(path: &Path, class: Class, policy: Policy, log: &DaemonLog) -> Outcome {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Outcome::Missing,
        Err(err) => {
            log.warn(&format!(
                "{} could not be examined ({err}), so this sweep could not check whether \
                 other accounts on this machine can read it.",
                path.display()
            ));
            return Outcome::Unchanged {
                at: 0,
                why: err.to_string(),
            };
        }
    };

    let current = meta.permissions().mode() & 0o777;
    let wanted = policy.mode_for(class);

    if current & !wanted == 0 {
        return Outcome::AlreadyTight;
    }

    let target = current & wanted;
    let mut perms = meta.permissions();
    perms.set_mode(target);
    if let Err(err) = std::fs::set_permissions(path, perms) {
        log.warn(&format!(
            "{} is mode {:04o} and could not be tightened to {:04o}: {err}. It is \
             readable by other accounts on this machine and this sweep did not \
             change that.",
            path.display(),
            current,
            target
        ));
        return Outcome::Unchanged {
            at: current,
            why: err.to_string(),
        };
    }

    log.warn(&format!(
        "{} has overly permissive permissions ({:04o}). Tightening to {:04o}.",
        path.display(),
        current,
        target
    ));
    Outcome::Tightened {
        from: current,
        to: target,
    }
}

pub fn tighten_directory(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(dir)?.permissions();
    if perms.mode() & 0o077 != 0 {
        perms.set_mode(0o700);
        std::fs::set_permissions(dir, perms)?;
    }
    Ok(())
}

pub fn create_with_mode(path: &Path, class: Class, policy: Policy) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::OpenOptions::new().read(true).write(true).create_new(true).mode(policy.mode_for(class)).open(path)
}

pub(crate) fn prepare_database(path: &Path, policy: Policy) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        if suffix.is_empty() {
            options.create(true).mode(policy.mode_for(Class::Data));
        }
        let file = match options.open(&name) {
            Ok(file) => file,
            Err(err) if !suffix.is_empty() && err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(std::io::Error::new(err.kind(), format!("Cannot protect database file {}: {err}", Path::new(&name).display()))),
        };
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("Database file {} is not a regular file", Path::new(&name).display())));
        }
        let mode = metadata.permissions().mode() & policy.mode_for(Class::Data);
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_mode_that_lets_the_group_write_is_refused() {
        for kept in ["0600", "0640"] {
            assert!(Policy::from_config(Some(kept)).is_ok(), "the control failed: {kept} was refused");
        }
        for loose in ["0660", "0620", "0670"] {
            let said = Policy::from_config(Some(loose)).err().unwrap_or_default();
            assert!(said.contains("0600") && said.contains("0640"), "file_permissions = {loose} lets anyone in the data group change data files and was accepted: {said:?}");
        }
    }

    #[test]
    fn configuration_authority_keeps_its_mode_under_a_loose_data_policy() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("configuration-mode-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = crate::storage::Layout::at(&root);
        let policy = crate::storage::perms::Policy::new(0o660);
        crate::setup::silent::run(&layout, policy).unwrap();
        let mut modes = vec![std::fs::metadata(layout.config()).unwrap().permissions().mode() & 0o777];
        let fresh = root.join("fresh/config.toml");
        crate::config::edit::set(&fresh, "max_turns", crate::config::edit::Setting::Int(3)).unwrap();
        modes.push(std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777);
        std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o660)).unwrap();
        crate::config::edit::set(&fresh, "max_turns", crate::config::edit::Setting::Int(4)).unwrap();
        modes.push(std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777);
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let directory = std::fs::File::open(&project).unwrap();
        crate::config::edit::edit_project(&directory, "max_turns", Some(crate::config::edit::Setting::Int(3))).unwrap();
        modes.push(std::fs::metadata(project.join("config.toml")).unwrap().permissions().mode() & 0o777);
        std::fs::set_permissions(layout.config(), std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::write(layout.secrets(), "fixture").unwrap();
        std::fs::set_permissions(layout.secrets(), std::fs::Permissions::from_mode(0o644)).unwrap();
        super::sweep(&layout, policy, &crate::daemon::log::DaemonLog::stderr_only());
        modes.extend([layout.config(), layout.secrets()].map(|path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777));
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(modes, vec![0o600; 6], "configuration and credentials must never follow the data policy");
    }

    #[test]
    fn fixed_trust_records_keep_their_modes_under_a_loose_data_policy() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("fixed-trust-mode-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = crate::storage::Layout::at(&root);
        let _held_root = crate::storage::Layout::hold_for_this_thread(layout.root());
        crate::storage::tree::ensure(&layout).unwrap();
        let cfg = crate::config::from_str_for_test("file_permissions = \"0640\"\n");
        crate::cli::display_redaction::with_configuration(cfg, || {
            crate::skills::pins::pin_version(&layout.skills(), "example", "1.0.0").unwrap();
            let key = root.join("fixture.pub");
            std::fs::write(&key, "RWQTTJ6cM+Of4UHFg9U/Gggssmue7nBJJ5WBmXGte9S/zn/Vuugb9K0g\n").unwrap();
            crate::skills::install::Keys::at(&root).add("example", &key).unwrap();
            let approval = crate::contribution::approval::Approval { kind: crate::contribution::Kind::Agent, name: "example".into(), version: "1.0.0".into(), trust: None, key: None, reach: crate::contribution::approval::Reach::new(), approved_at: String::new() };
            approval.write(&root).unwrap();
            crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_setting(&layout, "sandbox", "held"));
            crate::daemon::devices::ask_to_pair(&root, "fixture", "192.0.2.1").unwrap();
            crate::daemon::device_door::keys_command(&root, &["add", "example", "--agent", "example"], &root).unwrap();
            crate::daemon::credentials::set_the_password(&root, "a fixture password phrase").unwrap();
        });
        let paths = [layout.skills().join(crate::skills::pins::PINS_FILE), root.join("keys/example.pub"), root.join(crate::contribution::approval::FILE), crate::security::trust_log::kept_at(&layout), crate::daemon::credentials::password_path(&root), crate::daemon::devices::book_path(&root), root.join("device_keys.json")];
        let modes: Vec<_> = paths.iter().map(|path| (path.file_name().unwrap().to_string_lossy().into_owned(), std::fs::metadata(path).unwrap_or_else(|why| panic!("{}: {why}", path.display())).permissions().mode() & 0o777)).collect();
        std::fs::remove_dir_all(root).unwrap();
        for (name, mode) in modes { assert_eq!(mode, 0o600, "{name} followed the loose data policy"); }
    }

    #[test]
    fn the_sweep_tightens_a_loosened_dashboard_key_as_it_does_the_device_keys() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("dashboard-key-sweep-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let layout = crate::storage::Layout::at(&root);
        crate::storage::tree::ensure(&layout).unwrap();
        let key = crate::daemon::dashboard_tls::key_path(&root);
        let device_keys = root.join("device_keys.json");
        for path in [&key, &device_keys] {
            std::fs::write(path, b"fixture").unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        super::sweep(&layout, super::Policy::default(), &crate::daemon::log::DaemonLog::stderr_only());
        let mode = |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let (key_mode, device_mode) = (mode(&key), mode(&device_keys));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(device_mode, 0o600, "the control failed: the sweep did not tighten the device keys");
        assert_eq!(key_mode, 0o600, "the sweep left the dashboard's TLS private key readable by other accounts");
    }

    use super::*;
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        crate::storage::scratch::root().join(format!(
            "resolute-perm-{}-{:?}-{name}",
            std::process::id(),
            std::thread::current().id()
        ))
    }

    #[test]
    fn a_file_or_directory_the_sweep_cannot_examine_is_said_rather_than_passed_over() {
        let root = temp("unexamined");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        let unsearchable = layout.memory().join("unsearchable");
        let sealed = layout.memory().join("sealed");
        std::fs::create_dir_all(&unsearchable).unwrap();
        std::fs::create_dir_all(&sealed).unwrap();
        let hidden_file = unsearchable.join("MEMORY.md");
        std::fs::write(&hidden_file, "notes").unwrap();
        std::fs::write(sealed.join("MEMORY.md"), "notes").unwrap();
        let log_file = root.join("sweep.log");
        let control = sweep(&layout, Policy::default(), &DaemonLog::open(&log_file, false).unwrap());
        assert!(control.iter().all(|(_, outcome)| !matches!(outcome, Outcome::Unchanged { .. })), "the control failed: {control:?}");

        std::fs::set_permissions(&unsearchable, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let examinable_anyway = std::fs::metadata(&hidden_file).is_ok();
        let swept = sweep(&layout, Policy::default(), &DaemonLog::open(&log_file, false).unwrap());
        std::fs::set_permissions(&unsearchable, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o700)).unwrap();
        let said = std::fs::read_to_string(&log_file).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&root);
        if examinable_anyway {
            crate::enforcement::stood_down(
                "a file this account may not examine",
                Some("this account examined a file in a directory it may not search, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        let named = |path: &Path| swept.iter().any(|(row, outcome)| row.contains(&path.display().to_string()) && matches!(outcome, Outcome::Unchanged { .. }));
        assert!(named(&hidden_file), "a file the sweep could not examine was taken as missing: {swept:?}");
        assert!(named(&sealed), "a directory the sweep could not list was taken as empty: {swept:?}");
        assert!(
            said.contains(&hidden_file.display().to_string()) && said.contains(&sealed.display().to_string()),
            "the daemon log does not name what the sweep could not check: {said}"
        );
    }

    #[test]
    fn the_sweep_tightens_a_loose_secrets_file_and_a_loose_configuration() {
        let root = temp("sweep");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);

        std::fs::write(layout.secrets(), "key = \"tk-live\"").unwrap();
        std::fs::set_permissions(layout.secrets(), std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::write(layout.config(), "[model]\nid = \"x\"\napi_key = \"inline\"\n").unwrap();
        std::fs::set_permissions(layout.config(), std::fs::Permissions::from_mode(0o644)).unwrap();

        let changed = sweep(&layout, Policy::default(), &DaemonLog::stderr_only());

        let secrets_mode = std::fs::metadata(layout.secrets())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(secrets_mode, 0o600, "the secrets file was left readable");
        assert_eq!(changed.len(), 2, "{changed:?}");
        assert!(
            changed.iter().any(|(at, _)| at.ends_with("secrets.toml"))
                && changed.iter().any(|(at, _)| at.ends_with("config.toml")),
            "{changed:?}"
        );

        let config_mode = std::fs::metadata(layout.config())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            config_mode, 0o600,
            "the sweep left a configuration holding a credential readable by every account \
             on the machine"
        );

        assert!(sweep(&layout, Policy::default(), &DaemonLog::stderr_only()).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn configuration_authority_and_session_data_are_both_private() {
        let root = temp("sweep-private");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        std::fs::write(layout.config(), "[model]\nid = \"x\"\n").unwrap();
        std::fs::set_permissions(layout.config(), std::fs::Permissions::from_mode(0o644)).unwrap();
        let id = "s_0123456789abcdef";
        std::fs::create_dir_all(layout.session(id)).unwrap();
        std::fs::create_dir_all(layout.memory().join("project")).unwrap();
        let loose = [
            layout.session_events(id),
            layout.session_meta(id),
            layout.memory().join("project").join("MEMORY.md"),
        ];
        for path in &loose {
            std::fs::write(path, "x").unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }

        let changed = sweep(&layout, Policy::default(), &DaemonLog::stderr_only());

        let mode = |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&layout.config()), 0o600, "configuration authority was left shareable: {changed:?}");
        for path in &loose {
            assert_eq!(mode(path), 0o600, "{} was left at 0644: {changed:?}", path.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn data_files_default_to_0600() {
        let p = Policy::default();
        assert_eq!(p.mode_for(Class::Data), 0o600);
    }

    #[test]
    fn config_and_packages_are_0644() {
        let p = Policy::default();
        assert_eq!(p.mode_for(Class::Shareable), 0o644);
    }

    #[test]
    fn an_operator_may_widen_data_files_to_group() {
        let p = Policy::from_config(Some("0640")).unwrap();
        assert_eq!(p.mode_for(Class::Data), 0o640);
    }

    #[test]
    fn world_readable_data_files_are_refused() {
        let err = Policy::from_config(Some("0644")).unwrap_err();
        assert!(err.contains("world-accessible"), "{err}");
    }

    #[test]
    fn a_nonsense_mode_is_refused_not_guessed() {
        assert!(Policy::from_config(Some("rw-------")).is_err());
    }

    #[test]
    fn a_loose_file_is_tightened_and_reported() {
        let path = temp("loose");
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, b"x").unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o644);
        std::fs::set_permissions(&path, perms).unwrap();

        let log = DaemonLog::stderr_only();
        let outcome = enforce(&path, Class::Data, Policy::default(), &log);
        assert_eq!(
            outcome,
            Outcome::Tightened {
                from: 0o644,
                to: 0o600
            }
        );
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn an_already_tight_file_is_left_alone() {
        let path = temp("tight");
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, b"x").unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o600);
        std::fs::set_permissions(&path, perms).unwrap();

        let log = DaemonLog::stderr_only();
        assert_eq!(
            enforce(&path, Class::Data, Policy::default(), &log),
            Outcome::AlreadyTight
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_stricter_file_than_policy_is_not_loosened() {
        let path = temp("stricter");
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, b"x").unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o400);
        std::fs::set_permissions(&path, perms).unwrap();

        let log = DaemonLog::stderr_only();
        assert_eq!(
            enforce(&path, Class::Data, Policy::default(), &log),
            Outcome::AlreadyTight
        );
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o400);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_missing_file_is_not_an_error() {
        let log = DaemonLog::stderr_only();
        assert_eq!(
            enforce(&temp("absent"), Class::Data, Policy::default(), &log),
            Outcome::Missing
        );
    }

    #[test]
    fn created_files_get_the_policy_mode() {
        let path = temp("created");
        let _ = std::fs::remove_file(&path);
        create_with_mode(&path, Class::Data, Policy::default()).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_file(&path);
    }
}

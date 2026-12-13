pub(crate) mod account;
pub mod archive;
pub mod atomic;
pub mod birth;
pub mod filesystem;
pub mod automations;
pub mod confine;
pub mod cronreading;
pub mod drafts;
pub mod listing;
pub mod lock;
pub mod logrotate;
pub mod notes;
pub mod obstacle;
pub mod perms;
pub mod presence;
pub mod prompts;
pub mod schedule;
#[cfg(any(test, debug_assertions))]
pub mod scratch;
pub mod starters;
pub mod stores;
pub mod tree;

use std::path::{Path, PathBuf};

pub const PLUGIN_PRIVATE_ROOT: &str = ".private-root";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    root: PathBuf,
    runtime: Runtime,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Runtime {
    socket: Option<PathBuf>,
    daemon_log: Option<PathBuf>,
    pid: Option<PathBuf>,
}

pub const SOCKET_FILE: &str = "resolute.sock";

pub const DAEMON_LOG_FILE: &str = "daemon.log";

pub const PID_FILE: &str = "resolute.pid";

pub const NOT_A_SESSION: &str = "not-a-session-id";

pub fn child_named(base: &Path, name: &str) -> Option<PathBuf> {
    let mut parts = Path::new(name).components();
    match (parts.next(), parts.next()) {
        (Some(std::path::Component::Normal(only)), None) if only == name => {}
        _ => return None,
    }
    let dir = base.join(name);
    (dir.parent() == Some(base)).then_some(dir)
}

pub(crate) fn set_aside_step(record: &Path) -> String {
    let quoted = |path: &Path| format!("'{}'", path.display().to_string().replace('\'', "'\\''"));
    let mut aside = record.as_os_str().to_owned();
    aside.push(".damaged");
    format!("mv {} {}", quoted(record), quoted(Path::new(&aside)))
}

pub(crate) enum Removal {
    Whole,
    LeftAside(PathBuf, std::io::Error),
}

pub(crate) enum NotRemoved {
    Busy,
    Unmoved(std::io::Error),
}

impl NotRemoved {
    pub(crate) fn said(&self, name: &str, live: &Path) -> String {
        match self {
            NotRemoved::Busy => format!("`{name}` was not removed: it is being installed or removed in another process. Nothing was changed; retry after that finishes."),
            NotRemoved::Unmoved(why) => format!("`{name}` was not removed: {} could not be moved aside to be deleted ({why}). Nothing was changed.", live.display()),
        }
    }

    pub(crate) fn kind(&self) -> std::io::ErrorKind {
        match self {
            NotRemoved::Busy => std::io::ErrorKind::WouldBlock,
            NotRemoved::Unmoved(why) => why.kind(),
        }
    }
}

impl Removal {
    pub(crate) fn left(&self, name: &str) -> Option<String> {
        match self {
            Removal::Whole => None,
            Removal::LeftAside(aside, why) => Some(format!("`{name}` is removed and no longer installed, but what it held could not all be deleted from {} ({why}). Nothing reads it there; delete that folder by hand.", aside.display())),
        }
    }
}

fn left_by_an_ended_removal(name: &str) -> bool {
    let Some((kind, tail)) = name.strip_prefix('.').and_then(|rest| rest.split_once("-removing-")) else { return false };
    let Some((pid, count)) = tail.split_once('-') else { return false };
    let numeric = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if kind == "agent" || kind.is_empty() || !kind.bytes().all(|byte| byte.is_ascii_lowercase()) || !numeric(pid) || !numeric(count) {
        return false;
    }
    pid != std::process::id().to_string() && std::fs::symlink_metadata(Path::new("/proc").join(pid)).is_err_and(|why| why.kind() == std::io::ErrorKind::NotFound)
}

pub(crate) fn finish_earlier_removals(beside: &Path) -> Vec<String> {
    let Ok(listing) = listing::entries(beside) else { return Vec::new() };
    let mut said = Vec::new();
    for entry in listing.flatten() {
        let name = entry.file_name();
        if !name.to_str().is_some_and(left_by_an_ended_removal) || !listing::entry_type(&entry).is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let aside = entry.path();
        match std::fs::remove_dir_all(&aside) {
            Ok(()) => said.push(format!("Deleted what an interrupted removal left at {}.", aside.display())),
            Err(why) => said.push(format!("What an interrupted removal left at {} could not be deleted ({why}). Nothing reads it there; delete that folder by hand.", aside.display())),
        }
    }
    said
}

pub(crate) fn remove_whole(live: &Path, beside: &Path, kind: &str, guard: &Path) -> Result<Removal, NotRemoved> {
    let _ = finish_earlier_removals(beside);
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let held = lock::exclusive_within(guard, std::time::Duration::ZERO);
    if !held.was_taken() {
        return Err(match held.refused_kind() {
            std::io::ErrorKind::TimedOut => NotRemoved::Busy,
            refused => NotRemoved::Unmoved(std::io::Error::from(refused)),
        });
    }
    let aside = beside.join(format!(".{kind}-removing-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::rename(live, &aside).map_err(NotRemoved::Unmoved)?;
    for parent in [live.parent(), Some(beside)].into_iter().flatten() {
        let _ = std::fs::File::open(parent).and_then(|dir| dir.sync_all());
    }
    drop(held);
    match std::fs::remove_dir_all(&aside) {
        Ok(()) => {
            let _ = std::fs::File::open(beside).and_then(|dir| dir.sync_all());
            Ok(Removal::Whole)
        }
        Err(why) => Ok(Removal::LeftAside(aside, why)),
    }
}

static THE_DATA_ROOT_OF_THIS_PROCESS: std::sync::RwLock<Option<PathBuf>> = std::sync::RwLock::new(None);

#[cfg(test)]
thread_local! {
    static THE_DATA_ROOT_OF_THIS_TEST_THREAD: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) struct HeldForThisThread {
    before: Option<PathBuf>,
}

#[cfg(test)]
impl Drop for HeldForThisThread {
    fn drop(&mut self) {
        THE_DATA_ROOT_OF_THIS_TEST_THREAD.with(|held| held.replace(self.before.take()));
    }
}

#[cfg(test)]
std::thread_local! { static OPERATOR_LOOKUP_FAILURE: std::cell::RefCell<Option<Result<Layout, String>>> = const { std::cell::RefCell::new(None) }; }

#[cfg(test)]
pub(crate) fn with_operator_lookup_failure<T>(why: &str, run: impl FnOnce() -> T) -> T {
    with_operator_lookup(Err(why.into()), run)
}

#[cfg(test)]
pub(crate) fn with_operator_lookup<T>(found: Result<Layout, String>, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<Result<Layout, String>>);
    impl Drop for Restore {
        fn drop(&mut self) { OPERATOR_LOOKUP_FAILURE.with(|held| { held.replace(self.0.take()); }); }
    }
    let _restore = Restore(OPERATOR_LOOKUP_FAILURE.with(|held| held.replace(Some(found))));
    run()
}


impl Layout {
    pub fn resolve(env_home: Option<&Path>, data_root: Option<&Path>, user_home: Option<&Path>) -> Self {
        Self::try_resolve(env_home, data_root, user_home).unwrap_or_else(|why| panic!("{why}"))
    }

    pub fn try_resolve(env_home: Option<&Path>, data_root: Option<&Path>, user_home: Option<&Path>) -> Result<Self, String> {
        #[cfg(test)]
        if let Some(found) = OPERATOR_LOOKUP_FAILURE.with(|held| held.borrow().clone()) { return found; }
        Self::resolve_with_account(env_home, data_root, user_home, &account::current_home)
    }

    fn resolve_with_account(env_home: Option<&Path>, data_root: Option<&Path>, user_home: Option<&Path>, account: &dyn Fn() -> Result<PathBuf, String>) -> Result<Self, String> {
        let given = |path: Option<&Path>| path.filter(|path| !path.as_os_str().is_empty()).map(Path::to_path_buf);
        let root = match given(env_home).or_else(|| given(data_root)).or_else(|| given(user_home).map(|home| home.join(".resolute"))) {
            Some(root) => root,
            None => account()?.join(".resolute"),
        };
        Ok(Layout { root, runtime: Runtime::default() })
    }

    pub fn this_process_runs_on(root: &Path) {
        *THE_DATA_ROOT_OF_THIS_PROCESS.write().unwrap_or_else(|held| held.into_inner()) = Some(root.to_path_buf());
    }

    #[cfg(test)]
    pub(crate) fn hold_for_this_thread(root: &Path) -> HeldForThisThread {
        HeldForThisThread { before: THE_DATA_ROOT_OF_THIS_TEST_THREAD.with(|held| held.replace(Some(root.to_path_buf()))) }
    }

    pub fn held_by_this_process() -> Option<Self> {
        #[cfg(test)]
        if let Some(root) = THE_DATA_ROOT_OF_THIS_TEST_THREAD.with(|held| held.borrow().clone()) {
            return Some(Layout::at(root));
        }
        crate::daemon::registry::registry_of_this_worker()
            .map(|registry| registry.home().to_path_buf())
            .or_else(|| THE_DATA_ROOT_OF_THIS_PROCESS.read().unwrap_or_else(|held| held.into_inner()).clone())
            .map(Layout::at)
    }

    pub fn try_of_this_operator() -> Result<Self, String> {
        #[cfg(test)]
        if let Some(found) = OPERATOR_LOOKUP_FAILURE.with(|held| held.borrow().clone()) { return found; }

        Self::try_resolve(
            std::env::var_os("RESOLUTE_HOME").map(PathBuf::from).as_deref(),
            crate::config::load::system_data_root().as_deref(),
            std::env::var_os("HOME").map(PathBuf::from).as_deref(),
        )
    }

    pub fn of_this_operator() -> Self {
        Self::try_of_this_operator().unwrap_or_else(|why| panic!("{why}"))
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        Layout {
            root: root.into(),
            runtime: Runtime::default(),
        }
    }

    pub fn as_configured(mut self, config: Option<&crate::config::Config>) -> Self {
        self.runtime = Runtime {
            socket: self.named(config, "daemon.socket_path"),
            daemon_log: self.named(config, "daemon.log_path"),
            pid: self.named(config, "daemon.pid_path"),
        };
        self
    }

    fn named(&self, config: Option<&crate::config::Config>, key: &str) -> Option<PathBuf> {
        let named = crate::config::load::expand_home(
            config
                .and_then(|held| held.get(key))
                .and_then(|entry| entry.node.as_str())
                .filter(|named| !named.trim().is_empty())?,
        );
        Some(match named.is_absolute() {
            true => named,
            false => self.root.join(named),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn config(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn secrets(&self) -> PathBuf {
        crate::config::secrets_file_for(&self.root)
    }

    pub fn license_overrides(&self) -> PathBuf {
        self.root.join("license-overrides.toml")
    }

    pub fn socket(&self) -> PathBuf {
        self.runtime
            .socket
            .clone()
            .unwrap_or_else(|| self.root.join(SOCKET_FILE))
    }

    pub fn daemon_log(&self) -> PathBuf {
        self.runtime
            .daemon_log
            .clone()
            .unwrap_or_else(|| self.root.join(DAEMON_LOG_FILE))
    }

    pub fn pid(&self) -> PathBuf {
        self.runtime
            .pid
            .clone()
            .unwrap_or_else(|| self.root.join(PID_FILE))
    }

    pub fn rotated_log(&self, n: u32) -> PathBuf {
        let live = self.daemon_log();
        let name = live.file_name().unwrap_or_default().to_string_lossy();
        live.with_file_name(format!("{name}.{n}"))
    }

    pub fn compressed_log(&self, n: u32) -> PathBuf {
        let rotated = self.rotated_log(n);
        let name = rotated.file_name().unwrap_or_default().to_string_lossy();
        rotated.with_file_name(format!("{name}.gz"))
    }

    pub fn prompts(&self) -> PathBuf {
        self.root.join("prompts")
    }

    pub fn prompts_db(&self) -> PathBuf {
        self.prompts().join(stores::PROMPTS_FILE)
    }

    pub fn prompts_db_at_home_root(&self) -> PathBuf {
        self.root.join("prompts.db")
    }

    pub fn notes(&self) -> PathBuf {
        self.root.join("notes")
    }

    pub fn automations(&self) -> PathBuf {
        self.root.join("automations")
    }

    pub fn automation_results(&self) -> PathBuf {
        self.automations().join(stores::AUTOMATION_RESULTS_DIR)
    }

    pub fn schedule_dir(&self) -> PathBuf {
        self.root.join("schedule")
    }

    pub fn sessions(&self) -> PathBuf {
        self.root.join("sessions")
    }

    pub fn session(&self, id: &str) -> PathBuf {
        match child_named(&self.sessions(), id) {
            Some(dir) => dir,
            None => self.sessions().join(NOT_A_SESSION),
        }
    }

    pub fn session_events(&self, id: &str) -> PathBuf {
        self.session(id).join("events.jsonl")
    }

    pub fn session_cache(&self, id: &str) -> PathBuf {
        self.session(id).join("cache")
    }

    pub fn session_blob(&self, id: &str, hash: &str) -> PathBuf {
        self.session_cache(id).join(hash)
    }

    pub fn session_meta(&self, id: &str) -> PathBuf {
        self.session(id).join("meta.json")
    }

    pub fn memory(&self) -> PathBuf {
        self.root.join("memory")
    }

    pub fn classifier_cache(&self, project_path: &str) -> PathBuf {
        let hashed = crate::events::log::sha256_hex(project_path.as_bytes());
        let named = crate::memory::legacy_project_path_key(project_path);
        self.root
            .join("classified")
            .join(format!("{named}-{}", &hashed[..8]))
            .join(crate::sandbox::classifier::CACHE_FILE)
    }

    pub fn models(&self) -> PathBuf {
        self.root.join("models")
    }

    pub fn tools(&self) -> PathBuf {
        self.root.join("tools")
    }

    pub fn canaries(&self) -> PathBuf {
        self.tools().join("canary")
    }

    pub fn plugins(&self) -> PathBuf {
        self.root.join("plugins")
    }

    pub fn plugin_private_root(&self, plugin: &str) -> PathBuf {
        self.plugins().join(plugin).join(PLUGIN_PRIVATE_ROOT)
    }

    pub fn skills(&self) -> PathBuf {
        self.root.join("skills")
    }

    pub fn modes(&self) -> PathBuf {
        self.root.join("modes")
    }

    pub fn agents(&self) -> PathBuf {
        self.root.join("agents")
    }

    pub fn teams(&self) -> PathBuf {
        self.root.join("teams")
    }

    pub fn tasks(&self) -> PathBuf {
        self.root.join("tasks")
    }

    pub fn systemd_user(&self) -> PathBuf {
        self.root.join("systemd").join("user")
    }

    pub fn setup_marker(&self) -> PathBuf {
        self.root.join("setup-state.toml")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectLayout {
    root: PathBuf,
}

impl ProjectLayout {
    pub fn for_project(project_root: &Path) -> Self {
        ProjectLayout {
            root: project_root.join(".resolute"),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn config(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn secrets(&self) -> PathBuf {
        crate::config::secrets_file_for(&self.root)
    }

    pub fn context(&self) -> PathBuf {
        self.root.join("context.md")
    }

    pub fn handoff(&self) -> PathBuf {
        self.root.join("handoff.md")
    }

    pub fn project_toml(&self) -> PathBuf {
        self.root.join("project.toml")
    }

    pub fn scoreboard(&self) -> PathBuf {
        self.root.join("scoreboard.json")
    }

    pub fn metrics(&self) -> PathBuf {
        self.root.join("metrics.jsonl")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_account_home_refuses_instead_of_splitting_the_installation() {
        let refused = Layout::resolve_with_account(None, None, None, &|| Err("The operator repairs the account lookup or sets RESOLUTE_HOME.".into()));
        assert_eq!(refused.unwrap_err(), "The operator repairs the account lookup or sets RESOLUTE_HOME.");
        let found = Layout::resolve_with_account(None, None, None, &|| Ok(PathBuf::from("/home/remote"))).unwrap();
        assert_eq!(found.root(), Path::new("/home/remote/.resolute"));
        let explicit = Layout::resolve_with_account(Some(Path::new("/data")), None, None, &|| panic!("an explicit installation looked up the account")).unwrap();
        assert_eq!(explicit.root(), Path::new("/data"));
    }

    #[test]
    fn resolve_prefers_the_environment_variable() {
        let l = Layout::resolve(
            Some(Path::new("/env/root")),
            Some(Path::new("/cfg/root")),
            Some(Path::new("/home/op")),
        );
        assert_eq!(l.root(), Path::new("/env/root"));
    }

    #[test]
    fn resolve_falls_back_to_system_config_data_root() {
        let l = Layout::resolve(
            None,
            Some(Path::new("/cfg/root")),
            Some(Path::new("/home/op")),
        );
        assert_eq!(l.root(), Path::new("/cfg/root"));
    }

    #[test]
    fn a_home_that_is_unset_or_empty_never_makes_the_data_root_relative() {
        for (env_home, user_home) in [
            (None, None),
            (Some(Path::new("")), Some(Path::new(""))),
            (None, Some(Path::new(""))),
        ] {
            let l = Layout::resolve(env_home, None, user_home);
            assert!(
                l.root().is_absolute(),
                "with RESOLUTE_HOME {env_home:?} and HOME {user_home:?} the data root is `{}`, \
                 relative to whatever directory the command happens to run in",
                l.root().display()
            );
            assert!(l.root().ends_with(".resolute"), "{}", l.root().display());
        }
    }

    #[test]
    fn resolve_defaults_to_dot_resolute_in_the_users_home() {
        let l = Layout::resolve(None, None, Some(Path::new("/home/op")));
        assert_eq!(l.root(), Path::new("/home/op/.resolute"));
    }

    #[test]
    fn every_path_derives_from_the_root() {
        let l = Layout::at("/data");
        assert_eq!(l.config(), Path::new("/data/config.toml"));
        assert_eq!(l.secrets(), Path::new("/data/secrets.toml"));
        assert_eq!(l.socket(), Path::new("/data/resolute.sock"));
        assert_eq!(l.daemon_log(), Path::new("/data/daemon.log"));
        assert_eq!(l.rotated_log(1), Path::new("/data/daemon.log.1"));
        assert_eq!(l.compressed_log(3), Path::new("/data/daemon.log.3.gz"));
        assert_eq!(l.prompts_db(), Path::new("/data/prompts/library.db"));
        assert_eq!(l.prompts_db_at_home_root(), Path::new("/data/prompts.db"));
        assert_eq!(l.notes(), Path::new("/data/notes"));
        assert_eq!(
            l.automation_results(),
            Path::new("/data/automations/results")
        );
        assert_eq!(l.schedule_dir(), Path::new("/data/schedule"));
        assert_eq!(l.session("s_9f2c"), Path::new("/data/sessions/s_9f2c"));
        assert_eq!(l.canaries(), Path::new("/data/tools/canary"));
        assert_eq!(l.systemd_user(), Path::new("/data/systemd/user"));
    }

    #[test]
    fn subagent_sessions_are_siblings_not_children() {
        let l = Layout::at("/data");
        let parent = l.session("s_9f2c");
        let child = l.session("s_a1b3");
        assert_eq!(parent.parent(), child.parent());
        assert!(!child.starts_with(&parent));
    }

    #[test]
    fn project_paths_sit_under_dot_resolute() {
        let p = ProjectLayout::for_project(Path::new("/work/proj"));
        assert_eq!(p.root(), Path::new("/work/proj/.resolute"));
        assert_eq!(p.config(), Path::new("/work/proj/.resolute/config.toml"));
        assert_eq!(p.handoff(), Path::new("/work/proj/.resolute/handoff.md"));
        assert_eq!(p.metrics(), Path::new("/work/proj/.resolute/metrics.jsonl"));
    }
}

#[cfg(test)]
mod session_path_tests {
    use super::*;

    #[test]
    fn a_session_directory_is_a_child_of_the_sessions_directory_whatever_the_id() {
        let layout = Layout::at(std::path::PathBuf::from("/home/anybody/.resolute"));
        for spelling in [
            "../escaped",
            "../../escaped",
            "./escaped",
            "a/b",
            "..",
            ".",
            "",
        ] {
            let dir = layout.session(spelling);
            assert_eq!(
                dir.parent(),
                Some(layout.sessions().as_path()),
                "`{spelling}` maps to {}, which is not a child of the directory \
                 that holds the sessions, so a read or a write through it reaches \
                 outside the Resolute home",
                dir.display()
            );
        }
    }

    #[test]
    fn a_session_directory_for_a_real_id_is_the_one_named() {
        let layout = Layout::at(std::path::PathBuf::from("/home/anybody/.resolute"));
        assert_eq!(
            layout.session("s_4a2b3c9d"),
            layout.sessions().join("s_4a2b3c9d"),
            "a real id does not reach the directory it names, so the containment \
             above is holding everything out"
        );
    }
}

#[cfg(test)]
mod held_root_tests {
    use super::*;

    const GATE: &str = "RESOLUTE_HELD_ROOT_GATE";

    const PASSPHRASE: &str = "a long enough passphrase";

    fn listing(dir: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        let mut out = Vec::new();
        let mut walk = vec![dir.to_path_buf()];
        while let Some(at) = walk.pop() {
            for entry in std::fs::read_dir(&at).into_iter().flatten().flatten() {
                let path = entry.path();
                let found = std::fs::symlink_metadata(&path).unwrap();
                if found.is_dir() {
                    walk.push(path.clone());
                }
                let bytes = found.is_file().then(|| std::fs::read(&path).unwrap());
                out.push((path, bytes));
            }
        }
        out.sort();
        out
    }

    fn run_as(mode: &str, base: &Path) {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "storage::held_root_tests::a_process_holding_a_data_root_works_out_no_other", "--nocapture"])
            .env(GATE, format!("{mode}:{}", base.display()))
            .env("HOME", base.join(if mode.ends_with("linked") { "linked-home" } else { "home" }))
            .env_remove("RESOLUTE_HOME");
        if mode.ends_with("named") {
            command.env("RESOLUTE_HOME", base.join("data"));
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "the {mode} run failed:\n{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    }

    fn planted_in(mode: &str, base: &Path) -> PathBuf {
        if mode.ends_with("control") { base.join("data") } else { base.join("home/.resolute") }
    }

    fn held_run(mode: &str, base: &Path) {
        let data = base.join("data");
        if mode.starts_with("store") {
            crate::projects::person::unlock_the_person_key(&planted_in(mode, base), PASSPHRASE).unwrap();
            return;
        }
        if mode == "named" {
            assert!(Layout::held_by_this_process().is_none(), "the control failed: this run holds a data root, so the root RESOLUTE_HOME names is not what decides");
            assert_eq!(crate::tools::call::operators_own_memory(&data.join("memory/notes.md")).unwrap().as_deref(), Some(crate::tools::call::MEMORY_STORE), "a write into the memory store of the data root RESOLUTE_HOME names, a folder not called .resolute, is not known as the operator's own");
            assert!(crate::tools::call::operators_own_config(&data.join(crate::memory::identity::FILE)).unwrap().is_some(), "the memory identity file of the data root RESOLUTE_HOME names is not known as the operator's own");
            return;
        }
        let control = mode == "control";
        Layout::this_process_runs_on(&data);
        assert_eq!(crate::install::tools::current().is_some(), control, "the managed tools store was not decided by the data root this process holds");
        assert_eq!(crate::sandbox::recovery::registered_process_roots().is_err(), control, "the tool lifetimes were not read from the data root this process holds");
        let scanned = base.join("scanned");
        std::fs::write(&scanned, "nothing held here").unwrap();
        let read = crate::sandbox::redaction::a_held_key_is_in(&mut std::fs::File::open(&scanned).unwrap()).unwrap();
        assert_eq!(matches!(read, crate::sandbox::redaction::HeldKeyScan::Absent { read: Some(_) }), control, "the person key detectors were not loaded from the data root this process holds");
        assert_eq!(crate::tools::call::operators_own_memory(&data.join("memory/MEMORY.md")).unwrap().as_deref(), Some(crate::tools::call::MEMORY_STORE), "the memory store of the data root this process holds is not known as the operator's own");
        assert_eq!(
            crate::config::load_for_cwd(base).ok().and_then(|config| config.written_in_a_layer("max_turns").and_then(|entry| entry.origin.file.clone())),
            Some(data.join(crate::config::load::CONFIG_FILE)),
            "the configuration was loaded from a data root other than the one this process holds"
        );
        assert!(
            crate::tools::call::operators_own_config(&base.join("home/.resolute/tools/bin/planted")).unwrap().is_some(),
            "a native write into the default data root's managed tools store is no longer refused while another root is held"
        );
        assert!(crate::daemon::credentials::reset_command().contains(&data.display().to_string()), "the reset command names the default installation, not the one this process holds: {}", crate::daemon::credentials::reset_command());
        let project = base.join("work");
        std::fs::create_dir_all(project.join("deep")).unwrap();
        crate::projects::identity::listed_as(&data, &project).unwrap();
        assert_eq!(
            crate::config::load::Paths::discover_under(&data, &project.join("deep")).project_dir,
            std::fs::canonicalize(&project).unwrap().join(crate::config::load::PROJECT_DIR),
            "a session in a project's subfolder does not find the project through the id list of the data root it runs on"
        );
        let (url, peer) = crate::security::outbound::peer_reply_for_bound("application/json", serde_json::json!({"access_token": "fixture-issued", "refresh_token": "fixture-rotated"}).to_string());
        let refresh = crate::mcp::oauth::Refresh { server: "fixture".into(), token_url: url, client_id: "fixture-client".into(), refresh_token: Some("fixture-refresh".into()), client_secret: None };
        let issued = crate::mcp::oauth::refreshed_and_kept(&refresh);
        peer.join().unwrap();
        assert_eq!(issued.as_deref(), Ok("fixture-issued"));
        assert!(std::fs::read_to_string(Layout::at(&data).secrets()).is_ok_and(|kept| kept.contains("fixture-rotated")), "the rotated refresh token was not kept in the data root this process holds");
    }

    #[test]
    fn a_process_holding_a_data_root_works_out_no_other() {
        if let Some(asked) = std::env::var_os(GATE) {
            let asked = asked.to_string_lossy().to_string();
            let (mode, base) = asked.split_once(':').unwrap();
            return held_run(mode, Path::new(base));
        }
        for mode in ["held", "linked", "named", "control"] {
            let base = crate::storage::scratch::root().join(format!("held-root-{mode}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let default = base.join("home/.resolute");
            std::fs::create_dir_all(&default).unwrap();
            std::fs::create_dir_all(base.join("data")).unwrap();
            std::os::unix::fs::symlink(base.join("home"), base.join("linked-home")).unwrap();
            let planted = planted_in(mode, &base);
            std::fs::create_dir_all(planted.join("tools")).unwrap();
            std::fs::create_dir_all(planted.join("tool-lifetimes")).unwrap();
            std::fs::write(planted.join("tool-lifetimes/torn.json"), "{").unwrap();
            for root in [&default, &base.join("data")] {
                let config = root.join(crate::config::load::CONFIG_FILE);
                std::fs::write(&config, "max_turns = 3\n").unwrap();
                std::fs::set_permissions(&config, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
            }
            run_as(&format!("store-{mode}"), &base);
            let before = listing(&default);
            run_as(mode, &base);
            let after = listing(&default);
            let _ = std::fs::remove_dir_all(&base);
            assert_eq!(before, after, "a process holding the data root {}/data wrote under the default data root", base.display());
        }
    }
}

use std::ffi::CString;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::policy::{self, ResourceLimits};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    ReadOnly,
    ReadWrite,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub approved_roots: Vec<(PathBuf, String, u64)>,
    pub source: PathBuf,
    pub access: Access,
}

impl Mount {
    pub(crate) fn open_for_grant(&self) -> io::Result<std::fs::File> {
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::MetadataExt;
        let Some((root, _, _)) = self.approved_roots.iter().min_by_key(|(path, _, _)| path.components().count()) else {
            return hold_path_following(&self.source.canonicalize()?);
        };
        let changed = || io::Error::new(io::ErrorKind::PermissionDenied, "The approved path changed before launch. Ask the operator to approve its current path again.");
        if root.canonicalize()? != *root { return Err(changed()); }
        let mut opened = hold_path_entry(root)?;
        let mut at = root.clone();
        let check = |at: &Path, opened: &std::fs::File| -> io::Result<()> {
            let metadata = opened.metadata()?;
            if metadata.file_type().is_symlink() { return Err(changed()); }
            for (_, filesystem, ino) in self.approved_roots.iter().filter(|(path, _, _)| path == at) {
                if crate::storage::filesystem::of_file(opened, metadata.dev()) != *filesystem || metadata.ino() != *ino { return Err(changed()); }
            }
            Ok(())
        };
        check(&at, &opened)?;
        for component in self.source.strip_prefix(root).map_err(|_| changed())?.components() {
            let std::path::Component::Normal(name) = component else { return Err(changed()); };
            let name = CString::new(name.as_bytes())?;
            // SAFETY: the pathname is terminated and the parent descriptor stays open throughout openat.
            let fd = unsafe { libc::openat(opened.as_raw_fd(), name.as_ptr(), libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
            if fd < 0 { return Err(io::Error::last_os_error()); }
            // SAFETY: openat returned a new owned descriptor.
            opened = unsafe { std::fs::File::from_raw_fd(fd) };
            at.push(component.as_os_str());
            check(&at, &opened)?;
        }
        let source = std::fs::read_link(format!("/proc/self/fd/{}", opened.as_raw_fd()))?;
        if let Some(why) = super::protected::grant_refusal(&source).filter(|_| !crate::security::ssh_transport::launcher_mount_authorized(&source,self.access)) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
        }
        Ok(opened)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FsEnforcement {
    Enforced,
    UnavailableOnThisHost,
    DeclaredFull,
    InstalledUnconfined,
    ConfiguredServerUnconfined,
    NetworkOverrideUnconfined,
}

impl FsEnforcement {
    pub fn machine_name(self) -> &'static str {
        match self {
            FsEnforcement::Enforced => "enforced",
            FsEnforcement::UnavailableOnThisHost => "not_enforced_on_this_host",
            FsEnforcement::DeclaredFull => "declared_full",
            FsEnforcement::InstalledUnconfined => "installed_unconfined",
            FsEnforcement::ConfiguredServerUnconfined => "configured_server_unconfined",
            FsEnforcement::NetworkOverrideUnconfined => "network_override_unconfined",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FsEnforcement::Enforced => "(enforced)",
            FsEnforcement::UnavailableOnThisHost => "(declared, not enforced on this host)",
            FsEnforcement::DeclaredFull => "(declared full - nothing to enforce)",
            FsEnforcement::InstalledUnconfined => "(declared, plugin installed unconfined)",
            FsEnforcement::NetworkOverrideUnconfined => "(not confined: operator override rebel.overrides.server_without_network_enforcement = allow)",
            FsEnforcement::ConfiguredServerUnconfined => {
                "(configured server, no confinement offered)"
            }
        }
    }

    pub fn is_enforced(self) -> bool {
        self == FsEnforcement::Enforced
    }

    pub fn sentence(self) -> &'static str {
        match self {
            FsEnforcement::Enforced => "confined - its declared filesystem scope is enforced here",
            FsEnforcement::UnavailableOnThisHost => {
                "declared, but NOT enforced on this host - no mount namespace is available"
            }
            FsEnforcement::DeclaredFull => {
                "confined, but it asked for full filesystem access - there is no scope to enforce"
            }
            FsEnforcement::InstalledUnconfined => {
                "NOT confined - you installed it unconfined, so nothing it declared applies to it"
            }
            FsEnforcement::NetworkOverrideUnconfined => "NOT confined: the operator set rebel.overrides.server_without_network_enforcement = allow in their user configuration. This server runs with the account's full filesystem and network access. Remove that override, run `resolute setup` to enable network namespaces, and start a new session to require confinement again.",
            FsEnforcement::ConfiguredServerUnconfined => {
                "NOT confined - configured stdio MCP servers currently have no confined form"
            }
        }
    }

    pub fn plugin_is_confined(self) -> bool {
        !matches!(
            self,
            FsEnforcement::InstalledUnconfined | FsEnforcement::ConfiguredServerUnconfined | FsEnforcement::NetworkOverrideUnconfined
        )
    }

    pub fn predicted(
        confined: bool,
        access: crate::plugin::manifest::FsAccess,
        namespaces_available: bool,
    ) -> FsEnforcement {
        use crate::plugin::manifest::FsAccess;
        match (confined, access, namespaces_available) {
            (false, _, _) => FsEnforcement::InstalledUnconfined,
            (true, FsAccess::Full, _) => FsEnforcement::DeclaredFull,
            (true, _, false) => FsEnforcement::UnavailableOnThisHost,
            (true, _, true) => FsEnforcement::Enforced,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Sandbox {
    pub project_root: PathBuf,
    pub extra: Vec<Mount>,
    pub limits: ResourceLimits,
    pub network: bool,
    pub workdir: Option<PathBuf>,
    pub project_at_own_path: bool,
    pub tmp_from: Option<PathBuf>,
    pub scratch: Option<PathBuf>,
    pub home: Option<(PathBuf, PathBuf)>,
    pub parallel_environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
}

pub fn system_paths() -> Vec<PathBuf> {
    ["/usr", "/bin", "/sbin", "/lib", "/lib64"]
        .into_iter()
        .map(PathBuf::from)
        .filter(|path| path.exists() && !path.is_symlink() && path.is_dir())
        .collect()
}

const SYSTEM_BINARY_FILES: &[&str] = &["/etc/alternatives", "/etc/ld.so.cache"];

const SESSION_TOOL_SYSTEM_FILES: &[&str] = &[
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/nsswitch.conf",
    "/etc/passwd",
    "/etc/group",
    "/etc/ssl",
    "/etc/ca-certificates",
    "/etc/pki",
    "/etc/localtime",
    "/etc/gitconfig",
];

pub(crate) fn opened_as_it_is(path: &Path) -> io::Result<(PathBuf, Identity)> {
    use std::os::unix::fs::MetadataExt;
    let opened = hold_path_following(path)?;
    let real = std::fs::read_link(format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(&opened)))?;
    let meta = opened.metadata()?;
    Ok((real, (meta.dev(), meta.ino())))
}

fn home_visibility(dir: &Path) -> io::Result<bool> {
    kept_homes_in(Path::new(crate::config::load::SYSTEM_DIR)).map(|kept|would_show_one_of(dir,&kept))
}

pub(crate) fn would_show_resolute_home(dir: &Path) -> bool {
    match home_visibility(dir) {
        Ok(visible)=>visible,
        Err(why)=>{
            static SAID:std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeSet<String>>>=std::sync::OnceLock::new();
            let message=why.to_string();
            let mut said=SAID.get_or_init(Default::default).lock().unwrap_or_else(|poison|poison.into_inner());
            if said.insert(message.clone()) { crate::output::tell_whoever_acted(&message.to_string()); }
            true
        }
    }
}

fn kept_homes_in(system_dir: &Path) -> io::Result<Vec<PathBuf>> {
    let configured = crate::config::load::system_data_root_in(system_dir).map_err(|why|io::Error::new(io::ErrorKind::PermissionDenied,format!("Declared secrets could not be protected: {why}. The operator must repair the configuration before exposing a project or grant. The manual explains path access under \"When a file or project path is refused\".")))?;
    let mut kept = kept_homes(configured);
    let roots = kept.clone();
    let mut configs = vec![(system_dir.join(crate::config::load::CONFIG_FILE), system_dir.to_path_buf())];
    for root in roots {
        kept.extend(kept_stores_in(system_dir, &root)?);
        configs.push((crate::config::load::Paths::for_the_daemon(&root).config(crate::config::value::Layer::User).unwrap_or_else(|| root.join(crate::config::load::CONFIG_FILE)), root));
    }
    for (config, directory) in configs {
        let named = crate::config::load::declared_secrets_file(&config).map_err(|why| io::Error::new(io::ErrorKind::PermissionDenied, format!("Declared secrets could not be protected: {why}. The operator must repair the configuration before exposing a project or grant. The manual explains path access under \"When a file or project path is refused\".")))?;
        kept.push(crate::config::load::secrets_path(&directory, named.as_deref()));
    }
    Ok(kept)
}

fn kept_stores_in(system_dir: &Path, home: &Path) -> io::Result<Vec<PathBuf>> {
    let paths = crate::config::load::Paths { system_dir: system_dir.to_path_buf(), user_dir: home.to_path_buf(), project_dir: home.to_path_buf() };
    let config = crate::config::load::load_store_locations(&paths).map_err(|why| io::Error::new(io::ErrorKind::PermissionDenied, format!("Declared store locations could not be protected: {why}. The operator must repair the configuration before exposing a project or grant. The manual explains path access under \"When a file or project path is refused\".")))?;
    let roots = crate::storage::stores::Roots::resolve(&crate::storage::Layout::at(home), &config);
    let mut kept = crate::storage::stores::ALL.iter().map(|store| roots.get(*store).to_path_buf()).collect::<Vec<_>>();
    kept.push(roots.results_root().to_path_buf());
    Ok(kept)
}

fn kept_homes(configured: Option<PathBuf>) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    std::env::var_os("RESOLUTE_HOME")
        .map(PathBuf::from)
        .into_iter()
        .chain(home.iter().map(|home| home.join(".resolute")))
        .chain(crate::storage::Layout::held_by_this_process().map(|held| held.root().to_path_buf()))
        .chain(configured)
        .collect()
}

pub(crate) fn resolved_home_path(path: &Path) -> PathBuf {
    let mut at = if path.is_absolute() { path.to_path_buf() } else {
        std::env::current_dir().map(|cwd| cwd.join(path)).unwrap_or_else(|_| path.to_path_buf())
    };
    let mut pending = Vec::new();
    loop {
        if let Ok(mut resolved) = at.canonicalize() {
            for part in pending.into_iter().rev() {
                if part == std::ffi::OsStr::new("..") { resolved.pop(); }
                else if part != std::ffi::OsStr::new(".") { resolved.push(part); }
            }
            return resolved;
        }
        let Some(part) = at.components().next_back() else { return at; };
        pending.push(part.as_os_str().to_os_string());
        if !at.pop() { return at; }
    }
}

fn would_show_one_of(dir: &Path, kept: &[PathBuf]) -> bool {
    let resolved = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let dir = resolved.as_path();
    kept.iter().any(|kept| {
        let kept = resolved_home_path(kept);
        kept.starts_with(dir) || dir.starts_with(&kept)
    })
}

fn an_agents_own_folder(project: &Path, homes: &[PathBuf]) -> bool {
    let mut own = false;
    for kept in homes {
        let home = resolved_home_path(kept);
        if !would_show_one_of(project, std::slice::from_ref(kept)) { continue; }
        if home.starts_with(project) { return false; }
        let folders = home.join("agent-folders");
        let own_path = project.strip_prefix(&folders).is_ok_and(|relative| {
            matches!(relative.components().next(), Some(std::path::Component::Normal(_)))
        });
        if !own_path { return false; }
        own = true;
    }
    own
}

pub(crate) struct CheckedProject {
    pub path: PathBuf,
    pub opened: std::fs::File,
}

pub(crate) fn check_project_home(project: &Path, extra_home: Option<&Path>) -> io::Result<()> {
    let mut homes = kept_homes_in(Path::new(crate::config::load::SYSTEM_DIR))?;
    if let Some(home) = extra_home {
        homes.push(home.to_path_buf());
        homes.extend(kept_stores_in(Path::new(crate::config::load::SYSTEM_DIR), home)?);
    }
    if would_show_one_of(project, &homes) && !an_agents_own_folder(project, &homes) {
        let exposed = homes.iter().find(|home| would_show_one_of(project, std::slice::from_ref(home))).map(|home| resolved_home_path(home)).unwrap_or_else(|| project.to_path_buf());
        return Err(io::Error::other(format!("The project directory exposes Resolute's home or a protected secret or trusted store folder at {}. The operator must select a narrower project directory. The manual explains path access under \"When a file or project path is refused\".", exposed.display())));
    }
    Ok(())
}

pub(crate) fn checked_session_project(project: &Path) -> io::Result<CheckedProject> {
    checked_session_project_with_access(project, true)
}

pub(crate) fn checked_session_project_with_access(project: &Path, writable: bool) -> io::Result<CheckedProject> {
    let opened = hold_path_following(project)?;
    let project = std::fs::read_link(format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(&opened)))?;
    if !opened.metadata()?.is_dir() { return Err(io::Error::from_raw_os_error(libc::ENOTDIR)); }
    check_project_home(&project, None)?;
    if writable { reject_writable_fetch_settings(&project)?; }
    Ok(CheckedProject { path: project, opened })
}

pub(crate) fn directories_on_the_path() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let Some(path) = std::env::var_os("PATH") else {
        return Vec::new();
    };
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute() && dir.is_dir())
        .filter_map(|dir| dir.canonicalize().ok())
        .filter(|dir| dir != Path::new("/"))
        .filter(|dir| home.as_deref() != Some(dir.as_path()) && !would_show_resolute_home(dir))
        .filter(|dir| !system_paths().iter().any(|system| dir.starts_with(system)))
        .filter(|dir| !home.as_ref().is_some_and(|home| home.starts_with(dir)))
        .filter(|dir| super::protected::protected_place(dir).is_none() && super::protected::grant_refusal(dir).is_none())
        .collect()
}

fn system_symlinks() -> Vec<(PathBuf, PathBuf)> {
    ["/bin", "/sbin", "/lib", "/lib64"]
        .into_iter()
        .map(PathBuf::from)
        .filter(|path| path.is_symlink())
        .filter_map(|path| std::fs::read_link(&path).ok().map(|target| (path, target)))
        .collect()
}

#[cfg(test)]
thread_local! { static LANDLOCK_PROFILE_ROUTE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

#[cfg(test)]
pub(crate) struct LandlockProfileRoute(bool);

#[cfg(test)]
pub(crate) fn landlock_profile_route() -> LandlockProfileRoute {
    LandlockProfileRoute(LANDLOCK_PROFILE_ROUTE.with(|held| held.replace(true)))
}

#[cfg(test)]
impl Drop for LandlockProfileRoute {
    fn drop(&mut self) { LANDLOCK_PROFILE_ROUTE.with(|held| held.set(self.0)); }
}

impl Sandbox {
    pub fn for_project(project_root: impl Into<PathBuf>) -> Sandbox {
        Sandbox {
            project_root: project_root.into(),
            extra: system_paths()
                .into_iter()
                .chain(SYSTEM_BINARY_FILES.iter().map(PathBuf::from).filter(|path| path.exists()))
                .chain(super::netns::fetch_configuration().ok())
                .map(|source| Mount { approved_roots: Vec::new(),
                    source,
                    access: Access::ReadOnly,
                })
                .collect(),
            limits: policy::DEFAULT_LIMITS,
            network: false,
            workdir: None,
            project_at_own_path: false,
            tmp_from: None,
            scratch: None,
            home: None,
            parallel_environment: Vec::new(),
        }
    }

    pub fn for_session_tool(cwd: &Path, scratch: &Path, declared: &[Mount]) -> Sandbox {
        let mut sandbox = Sandbox::for_project(cwd);
        sandbox.project_at_own_path = true;
        sandbox.tmp_from = Some(scratch.join("tmp"));
        sandbox.scratch = Some(scratch.join("roots"));
        sandbox.workdir = Some(cwd.to_path_buf());
        sandbox.network = true;
        sandbox.parallel_environment = super::environment::given_to_a_tool(&super::environment::pass_through_for(Some(cwd)));
        sandbox.home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute() && home.is_dir() && home != Path::new("/"))
            .filter(|home| home != cwd && !home.starts_with("/tmp"))
            .map(|home| (home, scratch.join("home")));
        let read_only = SESSION_TOOL_SYSTEM_FILES
            .iter()
            .map(PathBuf::from)
            .filter(|path| path.exists())
            .chain(directories_on_the_path())
            .map(|source| Mount { approved_roots: Vec::new(),
                source,
                access: Access::ReadOnly,
            });
        let enclosing = crate::tools::paths::the_enclosing_repository(cwd);
        for mount in read_only.chain(declared.iter().cloned()) {
            let the_projects_repository = mount.access == Access::ReadOnly && enclosing.contains(&mount);
            if !sandbox.extra.iter().any(|held| held.source == mount.source)
                && (!cwd.starts_with(&mount.source) || the_projects_repository)
            {
                sandbox.extra.push(mount);
            }
        }
        sandbox
    }

    pub fn for_plugin(
        access: crate::plugin::manifest::FsAccess,
        project_root: &Path,
        private_root: &Path,
        package_dir: &Path,
        home: Option<&Path>,
    ) -> Option<Sandbox> {
        use crate::plugin::manifest::FsAccess;
        let mut sandbox = match access {
            FsAccess::Full => return None,
            FsAccess::None => Sandbox::for_project(private_root),
            FsAccess::Project | FsAccess::Home => Sandbox::for_project(project_root),
        };
        sandbox.extra.push(Mount { approved_roots: Vec::new(),
            source: package_dir.to_path_buf(),
            access: Access::ReadOnly,
        });
        sandbox.workdir = Some(package_dir.to_path_buf());
        if access == FsAccess::Home
            && let Some(home) = home
        {
            sandbox.extra.push(Mount { approved_roots: Vec::new(),
                source: home.to_path_buf(),
                access: Access::ReadWrite,
            });
        }
        Some(sandbox)
    }

    pub fn available() -> bool {
        #[cfg(test)]
        if LANDLOCK_PROFILE_ROUTE.with(std::cell::Cell::get) { return false; }
        static PROBED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *PROBED.get_or_init(|| user_namespaces_map_here() && a_tree_can_be_built_here())
    }
}

fn user_namespaces_map_here() -> bool {
    static PROBED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PROBED.get_or_init(probe_userns)
}

pub(super) fn scratch_base() -> PathBuf {
    let named = std::env::temp_dir();
    match named.is_absolute() && named != Path::new("/") {
        true => named,
        false => PathBuf::from("/tmp"),
    }
}

pub(crate) fn reject_writable_fetch_settings(path: &Path) -> io::Result<()> {
    let temporary = scratch_base();
    let temporary = temporary.canonicalize().map_err(|error| io::Error::new(error.kind(), scratch_refused(&temporary, &error)))?;
    let fetch_error = |error: io::Error| io::Error::new(error.kind(), format!("The session's trusted fetch settings cannot be opened: {error}. The operator must restore the session's temporary folder and its permissions, or restart the session after repairing TMPDIR outside every project and writable grant."));
    let fetch = super::netns::fetch_configuration().map_err(fetch_error)?;
    let fetch = fetch.canonicalize().map_err(fetch_error)?;
    for trusted in [&temporary, &fetch] {
        if trusted.starts_with(path) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("The writable path {} contains the folder the sandbox keeps its trusted fetch settings in ({}). The operator sets TMPDIR to a directory outside every project and grant, or narrows the grant. The manual explains this under \"When a file or project path is refused\".", path.display(), trusted.display())));
        }
    }
    Ok(())
}

pub(super) fn scratch_made_in(base: &Path, kind: &str) -> std::io::Result<PathBuf> {
    let dir = fresh_name_in(base, kind);
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(&dir)
        .map_err(|err| std::io::Error::new(err.kind(), scratch_refused(base, &err)))?;
    Ok(dir)
}

fn scratch_refused(base: &Path, err: &std::io::Error) -> String {
    format!(
        "the temporary directory {} cannot hold a tool's scratch folder ({err}). Tool scratch is made under TMPDIR, or /tmp when TMPDIR is not set; the operator must set TMPDIR to a writable directory or make {} writable. The manual explains path access under \"When a file or project path is refused\".",
        base.display(),
        base.display()
    )
}

static SCRATCH_REFUSED: std::sync::OnceLock<String> = std::sync::OnceLock::new();
static TREE_REFUSED: std::sync::OnceLock<String> = std::sync::OnceLock::new();

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Openat2 {
    Works,
    Refused(i32),
}

#[cfg(test)]
thread_local! {
    static OPENAT2_ANSWERS: std::cell::Cell<Option<Openat2>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn openat2_answers_for_this_thread(answer: Option<Openat2>) {
    OPENAT2_ANSWERS.with(|held| held.set(answer));
}

pub(crate) fn openat2_here() -> Openat2 {
    #[cfg(test)]
    if let Some(answer) = OPENAT2_ANSWERS.with(std::cell::Cell::get) { return answer; }
    static PROBED: std::sync::OnceLock<Openat2> = std::sync::OnceLock::new();
    *PROBED.get_or_init(|| {
        // SAFETY: openat2 of "." beneath the working directory as an O_PATH descriptor, closed at once; it reads and writes nothing.
        let fd = unsafe {
            let mut how: libc::open_how = std::mem::zeroed();
            how.flags = (libc::O_PATH | libc::O_CLOEXEC) as u64;
            how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS;
            libc::syscall(libc::SYS_openat2, libc::AT_FDCWD, c".".as_ptr(), &how, std::mem::size_of::<libc::open_how>())
        };
        if fd >= 0 {
            // SAFETY: a descriptor this probe was just handed and owns alone.
            unsafe { libc::close(fd as libc::c_int); }
            return Openat2::Works;
        }
        match std::io::Error::last_os_error().raw_os_error() {
            Some(errno @ (libc::ENOSYS | libc::EPERM)) => Openat2::Refused(errno),
            _ => Openat2::Works,
        }
    })
}

fn the_kernel_predates_openat2(release: Option<&str>) -> bool {
    let Some(release) = release else { return false };
    let mut numbers = release.split(|c: char| !c.is_ascii_digit()).filter(|part| !part.is_empty()).map(|part| part.parse::<u32>().unwrap_or(0));
    let (major, minor) = (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0));
    (major, minor) < (5, 6)
}

pub(crate) fn openat2_refused_reason(errno: i32, release: Option<&str>) -> String {
    let said = if errno == libc::ENOSYS { "ENOSYS" } else { "EPERM" };
    if errno == libc::ENOSYS && the_kernel_predates_openat2(release) {
        return format!(
            "the openat2 system call the sandbox makes its mount points with is missing ({said}) on kernel {}, which is older than 5.6, so the tool tree cannot be built and namespaces are off. The operator must upgrade the kernel to 5.12 or newer",
            release.unwrap_or("unknown")
        );
    }
    let unit = crate::storage::Layout::try_of_this_operator().map(|layout| crate::setup::systemd::unit_name_for(&layout)).unwrap_or_else(|_| "resolute".to_string());
    format!(
        "a seccomp filter refused the openat2 system call ({said}) the sandbox makes its mount points with, so the tool tree cannot be built and namespaces are off. Resolute's own unit sets no such filter, so it comes from a drop-in or a default that adds SystemCallFilter= or RestrictSUIDSGID= to the user unit the daemon runs under, or from a container's seccomp profile. The operator runs `systemctl --user cat {unit}.service` to see which drop-in sets it, removes that line or that drop-in, then runs `systemctl --user daemon-reload` and `resolute daemon restart`; in a container, the operator runs it with a seccomp profile that allows openat2"
    )
}

fn openat2_refusal_here() -> Option<String> {
    match openat2_here() {
        Openat2::Works => None,
        Openat2::Refused(errno) => Some(openat2_refused_reason(errno, crate::install::requirements::Kernel::probe().release.as_deref())),
    }
}

fn a_tree_can_be_built_here() -> bool {
    match a_tree_refusal_in(&scratch_base()) {
        Ok(None) => true,
        Ok(Some(failed)) => {
            let _ = TREE_REFUSED.set(failed);
            false
        }
        Err(refused) => {
            let _ = SCRATCH_REFUSED.set(refused);
            false
        }
    }
}

fn a_tree_refusal_in(base: &Path) -> Result<Option<String>, String> {
    let failed = match openat2_refusal_here() {
        Some(refused) => Some(refused),
        None => a_tree_can_be_built_in(base)?,
    };
    Ok(failed.map(|failed| format!("user namespaces work here, but a tool tree cannot be built inside one: {failed}")))
}

fn a_tree_can_be_built_in(base: &Path) -> Result<Option<String>, String> {
    a_tree_can_be_built_by(base, |project, scratch| {
        let tree = ToolTree::prepared_for(project, scratch, true, &[])?;
        Ok(Box::new(move || {
            // SAFETY: this runs between fork and exec and only enters a tree
            // whose strings were allocated before the fork.
            unsafe { tree.enter_here() }
        }))
    })
}

type Entering = Box<dyn FnMut() -> io::Result<()> + Send + Sync>;

fn a_tree_can_be_built_by(base: &Path, prepare: impl FnOnce(&Path, &Path) -> io::Result<Entering>) -> Result<Option<String>, String> {
    let scratch = scratch_made_in(base, "tree-probe").map_err(|err| err.to_string())?;
    let project = scratch.join("project");
    let failed = match std::fs::create_dir_all(&project).and_then(|()| prepare(&project, &scratch)) {
        Err(error) => Some(format!("the tool tree could not be prepared: {error}")),
        Ok(enter) => {
            let mut command = Command::new("sh");
            command
                .args(["-c", "exit 0"])
                .current_dir(&project)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            // SAFETY: the closure runs between fork and exec and only enters a tree
            // whose strings were allocated before the fork.
            unsafe {
                command.pre_exec(enter);
            }
            match command.status() {
                Err(error) => Some(format!("entering the tool tree failed: {error}")),
                Ok(status) if !status.success() => Some(format!("a program in the tool tree did not run ({status})")),
                Ok(_) => None,
            }
        }
    };
    let _ = std::fs::remove_dir_all(&scratch);
    Ok(failed)
}

const SYS_MOUNT_SETATTR: libc::c_long = 442;
const MOUNT_ATTR_RDONLY: u64 = 0x0000_0001;
const AT_RECURSIVE: libc::c_int = 0x8000;

#[repr(C)]
#[derive(Default)]
struct MountAttr {
    attr_set: u64,
    attr_clr: u64,
    propagation: u64,
    userns_fd: u64,
}

pub fn recursive_readonly_available() -> bool {
    static PROBED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PROBED.get_or_init(|| {
        let attr = MountAttr::default();
        let empty = c"";
        // SAFETY: a syscall with an invalid fd and an empty path. It cannot
        // succeed and cannot touch any mount.
        let rc = unsafe {
            libc::syscall(
                SYS_MOUNT_SETATTR,
                -1,
                empty.as_ptr(),
                0,
                &attr as *const MountAttr,
                std::mem::size_of::<MountAttr>(),
            )
        };
        if rc == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOSYS)
    })
}

fn recursive_readonly(target: *const libc::c_char) -> io::Result<()> {
    let attr = MountAttr { attr_set: MOUNT_ATTR_RDONLY, ..MountAttr::default() };
    // SAFETY: target is a terminated prepared path and attr outlives the call.
    let rc = unsafe {
        libc::syscall(SYS_MOUNT_SETATTR, libc::AT_FDCWD, target, AT_RECURSIVE,
            &attr as *const MountAttr, std::mem::size_of::<MountAttr>())
    };
    if rc != 0 { return Err(io::Error::last_os_error()); }
    Ok(())
}

fn recursive_readonly_or_refuse(recursive: io::Result<()>) -> io::Result<()> {
    match recursive {
        Ok(()) => Ok(()),
        Err(err) if err.raw_os_error() == Some(libc::ENOSYS) => Err(io::Error::from_raw_os_error(libc::ENOSYS)),
        Err(err) => Err(err),
    }
}

unsafe fn make_readonly(target: *const libc::c_char) -> io::Result<()> {
    recursive_readonly_or_refuse(recursive_readonly(target))
}

unsafe fn make_noexec(target: *const libc::c_char) -> io::Result<()> {
    let attr = MountAttr { attr_set: 8, ..MountAttr::default() };
    // SAFETY: the prepared target is terminated and attr outlives the syscall.
    if unsafe { libc::syscall(SYS_MOUNT_SETATTR, libc::AT_FDCWD, target, AT_RECURSIVE, &attr, std::mem::size_of::<MountAttr>()) } != 0 { return Err(io::Error::last_os_error()); }
    Ok(())
}

#[cfg(test)]
mod a_refused_openat2_is_named_with_its_cause {
    use super::*;

    struct Answers;

    impl Drop for Answers {
        fn drop(&mut self) {
            openat2_answers_for_this_thread(None);
        }
    }

    #[test]
    fn a_seccomp_filter_refusing_openat2_is_named_with_where_it_comes_from_and_the_repair() {
        let _answers = Answers;
        assert_eq!(openat2_here(), Openat2::Works, "the control failed: openat2 is refused on this host itself, so the injected rows below prove nothing about the seam");
        openat2_answers_for_this_thread(Some(Openat2::Works));
        assert_eq!(openat2_refusal_here(), None, "the control failed: a working openat2 is reported as refused");
        for (errno, named) in [(libc::ENOSYS, "ENOSYS"), (libc::EPERM, "EPERM")] {
            openat2_answers_for_this_thread(Some(Openat2::Refused(errno)));
            let probed = a_tree_refusal_in(&scratch_base()).expect("the scratch folder could not be made").unwrap_or_default();
            for needed in ["a tool tree cannot be built inside one", "a seccomp filter refused the openat2 system call", named, "SystemCallFilter=", "RestrictSUIDSGID=", "drop-in", "container's seccomp profile", "`systemctl --user cat ", ".service`", "`systemctl --user daemon-reload`", "`resolute daemon restart`", "allows openat2"] {
                assert!(probed.contains(needed), "with openat2 refused by {named}, the reason namespaces are off does not say `{needed}`: {probed}");
            }
            assert!(!probed.contains("Function not implemented") && !probed.contains("os error"), "the reason is still the bare kernel error: {probed}");
            assert!(!probed.contains("resolute setup systemd"), "the reason names a repair that does not remove a drop-in: {probed}");
        }
        let old = openat2_refused_reason(libc::ENOSYS, Some("5.4.0-150-generic"));
        assert!(old.contains("older than 5.6") && old.contains("5.4.0-150-generic") && !old.contains("seccomp"), "a kernel without openat2 is blamed on a filter: {old}");
        let filtered_old = openat2_refused_reason(libc::EPERM, Some("5.4.0-150-generic"));
        assert!(filtered_old.contains("seccomp filter"), "EPERM, which only a filter returns, is blamed on the kernel's age: {filtered_old}");
        assert!(openat2_refused_reason(libc::ENOSYS, Some("6.8.0-90-generic")).contains("seccomp filter"), "an ENOSYS on a kernel that has openat2 is not blamed on a filter");
    }
}

#[cfg(test)]
mod recursive_tests {
    use super::*;

    #[test]
    fn the_probe_answers_without_touching_a_single_mount() {
        let first = recursive_readonly_available();
        assert_eq!(
            first,
            recursive_readonly_available(),
            "the answer is cached"
        );
        assert!(
            std::fs::metadata("/tmp").is_ok(),
            "the probe disturbed the filesystem"
        );
    }

    #[test]
    fn a_recursive_attempt_on_a_path_we_do_not_own_fails_rather_than_panicking() {
        let path = c"/proc/self/nonexistent-for-this-test";
        assert!(recursive_readonly(path.as_ptr()).is_err());
    }

    #[test]
    fn the_struct_is_the_size_the_kernel_expects() {
        assert_eq!(std::mem::size_of::<MountAttr>(), 32);
    }
}

fn probe_userns() -> bool {
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };

    // SAFETY: the child performs a handful of syscalls and `_exit`s. It never
    // returns into Rust, allocates, or runs a destructor.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return false;
    }
    if pid == 0 {
        unsafe {
            if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) != 0 {
                libc::_exit(1);
            }
            if !write_file(SETGROUPS.as_ptr() as *const libc::c_char, b"deny\n") {
                libc::_exit(2);
            }
            let mut buffer = [0u8; 32];
            let written = write_uid_line(&mut buffer, uid);
            if !write_file(UID_MAP.as_ptr() as *const libc::c_char, written) {
                libc::_exit(3);
            }
            libc::_exit(0);
        }
    }
    super::exit_code_of(pid) == Some(0)
}

pub(super) fn write_uid_line(buffer: &mut [u8; 32], uid: libc::uid_t) -> &[u8] {
    let mut at = 0;
    let put_number = |buffer: &mut [u8; 32], at: &mut usize, mut value: u32| {
        let mut digits = [0u8; 10];
        let mut n = 0;
        loop {
            digits[n] = b'0' + (value % 10) as u8;
            value /= 10;
            n += 1;
            if value == 0 {
                break;
            }
        }
        for i in (0..n).rev() {
            buffer[*at] = digits[i];
            *at += 1;
        }
    };
    put_number(buffer, &mut at, uid);
    buffer[at] = b' ';
    at += 1;
    put_number(buffer, &mut at, uid);
    buffer[at] = b' ';
    at += 1;
    buffer[at] = b'1';
    at += 1;
    buffer[at] = b'\n';
    at += 1;
    &buffer[..at]
}

pub const APPARMOR_REPAIR: &str = "Sandbox degraded: AppArmor restricts unprivileged user namespaces (kernel.apparmor_restrict_unprivileged_userns=1). The narrow Resolute profile offered by resolute setup permits namespaces for the packaged binary only. Manual alternative: sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0. This removes the AppArmor user-namespace restriction for all unprivileged programs until reboot; it does not disable AppArmor's other rules. Restart the daemon and run resolute doctor after either change.";

pub fn apparmor_repair_when_degraded() -> Option<&'static str> {
    (!Sandbox::available() && apparmor_restricts_user_namespaces()).then_some(APPARMOR_REPAIR)
}

pub fn apparmor_restricts_user_namespaces() -> bool {
    std::fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns")
        .is_ok_and(|value| value.trim() == "1")
}

pub fn unavailable_reason() -> Option<&'static str> {
    if Sandbox::available() {
        return None;
    }
    if let Some(refused) = SCRATCH_REFUSED.get() {
        return Some(refused.as_str());
    }
    if !crate::install::requirements::Kernel::probe().user_namespaces {
        return Some("the kernel has no unprivileged user namespaces");
    }
    if user_namespaces_map_here() {
        if let Some(failed) = TREE_REFUSED.get() {
            return Some(failed.as_str());
        }
        return Some(
            "user namespaces work here, but a mount inside one is refused, as an AppArmor \
             profile or a container run without privileges does",
        );
    }
    if apparmor_restricts_user_namespaces() {
        return Some("AppArmor restricts unprivileged user namespaces on this host (kernel.apparmor_restrict_unprivileged_userns=1)");
    }
    Some("the kernel reports user namespaces and refuses to map a uid into one")
}

struct MarkerLink {
    original: std::fs::File,
    projected: std::fs::File,
    projected_path: CString,
    target: CString,
    stage: usize,
    diagnostic: Vec<u8>,
}

struct TemporaryMountPoint {
    parent: CString,
    name: CString,
}

fn temporary_mountpoints(tmp: &Path, targets: impl IntoIterator<Item = (PathBuf, bool)>) -> io::Result<(Vec<TemporaryMountPoint>, Vec<TemporaryMountPoint>)> {
    let mut directories = std::collections::BTreeSet::new();
    let mut files = std::collections::BTreeSet::new();
    for (target, directory) in targets {
        if target == tmp || !target.starts_with(tmp) { continue; }
        if directory { directories.insert(target.clone()); } else { files.insert(target.clone()); }
        for parent in target.ancestors().skip(1).take_while(|parent| *parent != tmp) { directories.insert(parent.to_path_buf()); }
    }
    if directories.iter().any(|directory| files.contains(directory)) {
        return Err(io::Error::other("A temporary mount target is both a file and a directory. The operator must remove conflicting grants and retry."));
    }
    let point = |path: PathBuf| -> io::Result<TemporaryMountPoint> {
        let relative = path.strip_prefix(tmp).map_err(io::Error::other)?;
        let parent = relative.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let name = relative.file_name().ok_or_else(|| io::Error::other("A temporary mount target has no name. The operator must repair the grant path and retry."))?;
        Ok(TemporaryMountPoint { parent:cstring(parent)?, name:CString::new(name.as_encoded_bytes())? })
    };
    Ok((directories.into_iter().map(point).collect::<io::Result<_>>()?, files.into_iter().map(point).collect::<io::Result<_>>()?))
}

fn refresh_temporary_mountpoints(plan: &mut Plan) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let path = |text: &CString| PathBuf::from(std::ffi::OsStr::from_bytes(text.as_bytes()));
    let mut targets: Vec<_> = plan.binds.iter().map(|(source,target,_,_)| (path(target), path(source).is_dir())).collect();
    targets.push((path(&plan.project_target), true));
    if let Some((_,target,opened,_)) = &plan.marker { targets.push((path(target), opened.metadata()?.is_dir())); }
    for (_,target,opened) in &plan.automation { targets.push((path(target), opened.metadata()?.is_dir())); }
    (plan.tmp_dirs, plan.tmp_files) = temporary_mountpoints(&path(&plan.tmp), targets)?;
    Ok(())
}

// SAFETY: the path is terminated and live; the descriptor is a held temporary root or parent, and openat2 refuses traversal through symlinks or outside that descriptor.
unsafe fn temporary_open_at(root: std::os::fd::RawFd, path: &CString, flags: libc::c_int, mode: u64) -> io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd;
    unsafe {
        let mut how: libc::open_how = std::mem::zeroed();
        how.flags = flags as u64;
        how.mode = mode;
        how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS;
        let fd = libc::syscall(libc::SYS_openat2, root, path.as_ptr(), &how, std::mem::size_of::<libc::open_how>());
        if fd < 0 { return Err(io::Error::last_os_error()); }
        Ok(std::os::fd::OwnedFd::from_raw_fd(fd as libc::c_int))
    }
}

// SAFETY: all names were prepared before fork. Only open, openat2, mkdirat, fstat and close run here; every new entry is beneath the held temporary root.
unsafe fn prepare_temporary_mountpoints(plan: &Plan) -> io::Result<()> {
    use std::os::fd::{AsRawFd, FromRawFd};
    unsafe {
        let fd = libc::open(plan.tmp.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC);
        if fd < 0 { return Err(io::Error::last_os_error()); }
        let root = std::os::fd::OwnedFd::from_raw_fd(fd);
        let directory = libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        for point in &plan.tmp_dirs {
            let parent = temporary_open_at(root.as_raw_fd(), &point.parent, directory, 0)?;
            if libc::mkdirat(parent.as_raw_fd(), point.name.as_ptr(), 0o700) != 0 && *libc::__errno_location() != libc::EEXIST { return Err(io::Error::last_os_error()); }
            let _held = temporary_open_at(parent.as_raw_fd(), &point.name, directory, 0)?;
        }
        for point in &plan.tmp_files {
            let parent = temporary_open_at(root.as_raw_fd(), &point.parent, directory, 0)?;
            let created = temporary_open_at(parent.as_raw_fd(), &point.name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600);
            let held = match created {
                Ok(held) => held,
                Err(error) if error.raw_os_error() == Some(libc::EEXIST) => temporary_open_at(parent.as_raw_fd(), &point.name, libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0)?,
                Err(error) => return Err(error),
            };
            let mut metadata: libc::stat = std::mem::zeroed();
            if libc::fstat(held.as_raw_fd(), &mut metadata) != 0 { return Err(io::Error::last_os_error()); }
            if metadata.st_mode & libc::S_IFMT != libc::S_IFREG { return Err(io::Error::from_raw_os_error(libc::ELOOP)); }
        }
        Ok(())
    }
}

struct Plan {
    uid_map: Vec<u8>,
    gid_map: Vec<u8>,
    newroot: CString,
    put_old: CString,
    proc_target: CString,
    project_source: CString,
    project_identity: Option<Identity>,
    project_target: CString,
    project_read_only: bool,
    noexec: Vec<CString>,
    automation: Vec<(CString, CString, std::fs::File)>,
    automation_stages: Vec<usize>,
    automation_read_only: Vec<bool>,
    virtual_environment_read_only: bool,
    runtime_prefix_read_only: bool,
    marker: Option<(CString, CString, std::fs::File, bool)>,
    marker_links: Vec<MarkerLink>,
    marker_resolutions: Vec<(CString, std::fs::File)>,
    alias_pins: Vec<(std::fs::File, u64)>,
    alias_entries: Vec<(CString, Identity)>,
    absent_ancestors: Vec<(CString, CString, std::fs::File, usize)>,
    absent_places: Vec<(CString, CString, CString, std::fs::File, usize)>,
    binds: Vec<Bind>,
    parallel_binds: Vec<ParallelBind>,
    control_mounts: Vec<CString>,
    workdir: Option<CString>,
    tmp: CString,
    tmp_source: Option<CString>,
    evidence_tmp: Option<(CString, CString)>,
    tmp_held: Option<std::fs::File>,
    tmp_dirs: Vec<TemporaryMountPoint>,
    tmp_files: Vec<TemporaryMountPoint>,
    dev_targets: Vec<(CString, CString)>,
    clone_flags: libc::c_int,
    limits: ResourceLimits,
}

struct ParallelBind {
    source: std::fs::File,
    source_path: CString,
    destination: std::fs::File,
    target: CString,
    components: Vec<CString>,
    directory: bool,
}

type Identity = (u64, u64);

type Bind = (CString, CString, bool, Option<Identity>);

type ResolvedMount = (PathBuf, Mount, Option<Identity>);

fn cstring(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| io::Error::other(format!("{} contains a NUL byte. The operator must select a filesystem path without NUL bytes. The manual explains path access under \"When a file or project path is refused\".", path.display())))
}

static FRESH_NAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn fresh_root_in(base: &Path) -> PathBuf {
    fresh_name_in(base, "ns")
}

fn fresh_name_in(base: &Path, kind: &str) -> PathBuf {
    base.join(format!(
        "resolute-{kind}-{}-{}-{}",
        std::process::id(),
        FRESH_NAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ))
}

impl Sandbox {
    fn resolved_mounts(&self, operator_memory: Option<(&Path, Access)>) -> io::Result<Vec<ResolvedMount>> {
        let operator_memory = operator_memory.map(|(path, access)| path.canonicalize().map(|path| (path, access))).transpose()?;
        self.extra.iter().map(|mount| {
            if mount.source.components().any(|part| part == std::path::Component::ParentDir) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "A declared grant contains a parent component. The operator must name its absolute path without .. components. The manual explains path access under \"When a file or project path is refused\"."));
            }
            let named = mount.source.canonicalize().unwrap_or_else(|_| mount.source.clone());
            let approved = mount.open_for_grant().map_err(|err| io::Error::new(err.kind(), format!("{} could not be opened before it is granted to this tool: {err}. The operator must repair the declared grant path and its permissions. The manual explains path access under \"When a file or project path is refused\".", named.display())))?;
            let metadata = approved.metadata()?;
            let held = Some((std::fs::read_link(format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(&approved)))?, {
                use std::os::unix::fs::MetadataExt;
                (metadata.dev(), metadata.ino())
            }));
            let source = held.as_ref().map(|(real, _)| real.clone()).unwrap_or(named);
            if mount.access == Access::ReadWrite { reject_writable_fetch_settings(&source)?; }
            if self.project_at_own_path && home_visibility(&source)?
                && !crate::security::ssh_transport::launcher_mount_authorized(&source,mount.access)
                && !crate::install::tools::mount_is_authorized(&source, mount.access)
                && !operator_memory.as_ref().is_some_and(|(path, access)| path == &source && *access == mount.access) {
                return Err(io::Error::other("A declared filesystem grant exposes Resolute's home. The operator must narrow the grant to a project directory. The manual explains path access under \"When a file or project path is refused\"."));
            }
            if mount.access == Access::ReadWrite && home_visibility(&source)?
                && !crate::security::ssh_transport::launcher_mount_authorized(&source,mount.access)
                && !crate::install::tools::mount_is_authorized(&source, mount.access)
                && !operator_memory.as_ref().is_some_and(|(path, access)| path == &source && *access == Access::ReadWrite) {
                let home = std::env::var_os("HOME").map(PathBuf::from);
                return Err(io::Error::other(match home.as_deref().map(|home| home.canonicalize().unwrap_or_else(|_| home.to_path_buf())) {
                    Some(home) if home == source => format!(
                        "{} is the home folder, and it holds Resolute's home, so a confined program is not given it to write. A plugin that declares `filesystem = \"home\"` needs the folders it works in declared instead; the operator can tell its author, or run it unconfined.",
                        source.display()
                    ),
                    _ => format!(
                        "{} holds or is Resolute's home, so a confined program is not given it to write. The operator must narrow the grant to the folder the work is in. The manual explains path access under \"When a file or project path is refused\".",
                        source.display()
                    ),
                }));
            }
            Ok((mount.source.clone(), Mount { approved_roots: mount.approved_roots.clone(), source, access: mount.access }, held.map(|(_, identity)| identity)))
        }).collect()
    }

    fn plan(&self) -> io::Result<Plan> {
        self.plan_with_operator_memory(None)
    }

    fn plan_with_operator_memory(&self, operator_memory: Option<(&Path, Access)>) -> io::Result<Plan> {
        self.plan_with_project_view(operator_memory, None, true)
    }

    fn parallel_profile_bindings(&self, newroot: &Path) -> io::Result<Vec<ParallelBind>> {
        use std::os::unix::fs::OpenOptionsExt;
        let mut parallel_binds = Vec::new();
        if let Some((home, scratch_home)) = &self.home {
            let scratch = scratch_home.parent().ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
            let names = super::netns::parallel_home_names(home, self.parallel_environment.iter().cloned())?;
            let places = super::netns::prepare_parallel_home(scratch, &names)?;
            let fetch = super::netns::fetch_configuration()?;
            for place in places {
                let source = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC).open(fetch.join(if place.directory { "parallel" } else { "parallelrc" }))?;
                let target = newroot.join(home.strip_prefix("/").unwrap_or(home)).join(&place.relative);
                let components = target.components().filter_map(|part| match part { std::path::Component::Normal(name) => Some(cstring(Path::new(name))), _ => None }).collect::<io::Result<_>>()?;
                parallel_binds.push(ParallelBind { source, source_path: cstring(&fetch.join(if place.directory { "parallel" } else { "parallelrc" }).canonicalize()?)?, destination: place.opened, target: cstring(&target)?, components, directory: place.directory });
            }
        }
        Ok(parallel_binds)
    }

    fn plan_with_project_view(&self, operator_memory: Option<(&Path, Access)>, project_view: Option<&Path>, project_writable: bool) -> io::Result<Plan> {
        use std::os::unix::fs::MetadataExt;
        let (project_source, project_identity) = if self.project_at_own_path {
            let checked = checked_session_project_with_access(&self.project_root, project_writable)?;
            let metadata = checked.opened.metadata()?;
            (checked.path, Some((metadata.dev(), metadata.ino())))
        } else {
            match opened_as_it_is(&self.project_root) {
                Ok((source, identity)) => (source, Some(identity)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (self.project_root.clone(), None),
                Err(error) => return Err(error),
            }
        };
        if project_writable && !self.project_at_own_path { reject_writable_fetch_settings(&project_source)?; }
        // SAFETY: getuid/getgid cannot fail.
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };

        let named_root = fresh_root_in(&self.scratch.clone().unwrap_or_else(std::env::temp_dir));
        let newroot = crate::tools::paths::resolve_as_the_kernel_walks(&named_root).map_err(|error| io::Error::other(format!("The sandbox scratch path could not be resolved: {error}. The operator must set TMPDIR to a stable writable directory without unresolved links. The manual explains path access under \"When a file or project path is refused\".")))?;
        let project_target = match self.project_at_own_path {
            true => { let view = project_view.unwrap_or(&self.project_root); newroot.join(view.strip_prefix("/").unwrap_or(view)) },
            false => newroot.join("project"),
        };

        let mut clone_flags =
            libc::CLONE_NEWUSER | libc::CLONE_NEWNS | libc::CLONE_NEWPID | libc::CLONE_NEWIPC;
        if !self.network {
            clone_flags |= libc::CLONE_NEWNET;
        }

        let extra = self.resolved_mounts(operator_memory)?;
        let mut binds = Vec::new();
        if let Some((home, scratch_home)) = &self.home {
            binds.push((
                cstring(scratch_home)?,
                cstring(&newroot.join(home.strip_prefix("/").unwrap_or(home)))?,
                false,
                None,
            ));
        }
        let parallel_binds = self.parallel_profile_bindings(&newroot)?;
        let (tmp_dirs, tmp_files) = temporary_mountpoints(&newroot.join("tmp"), extra.iter().map(|(named, mount, _)| (newroot.join(named.strip_prefix("/").unwrap_or(named)), mount.source.is_dir())).chain(std::iter::once((project_target.clone(), true))).chain(self.home.iter().map(|(home, _)| (newroot.join(home.strip_prefix("/").unwrap_or(home)), true))))?;
        for (named, mount, identity) in &extra {
            let target = newroot.join(named.strip_prefix("/").unwrap_or(named));
            binds.push((
                cstring(&mount.source)?,
                cstring(&target)?,
                mount.access == Access::ReadOnly,
                *identity,
            ));
        }

        let mut dev_targets = Vec::new();
        for node in ["/dev/null", "/dev/zero", "/dev/urandom"] {
            let source = PathBuf::from(node);
            let target = newroot.join(node.trim_start_matches('/'));
            dev_targets.push((cstring(&source)?, cstring(&target)?));
        }

        use std::os::unix::ffi::OsStrExt;
        let controls = super::cgroup::control_mounts()?;
        let mut control_targets = std::collections::BTreeSet::new();
        let mut protect = |source: &Path, target: &Path| {
            let source = source.canonicalize().unwrap_or_else(|_| source.to_path_buf());
            for control in &controls {
                if let Ok(beneath) = control.strip_prefix(&source) { control_targets.insert(target.join(beneath)); }
                else if source.starts_with(control) { control_targets.insert(target.to_path_buf()); }
            }
        };
        protect(&project_source, &project_target);
        for (source, target, _, _) in &binds {
            protect(Path::new(std::ffi::OsStr::from_bytes(source.to_bytes())), Path::new(std::ffi::OsStr::from_bytes(target.to_bytes())));
        }
        if let Some(source) = &self.tmp_from { protect(source, &newroot.join("tmp")); }
        let control_mounts = control_targets.into_iter().map(|target| {
            let inside = target.strip_prefix(&newroot).map_err(|_| io::Error::other("A cgroup control mount lies outside the prepared tool tree. The operator should run `resolute doctor` and report the mount layout to the Resolute maintainer. The manual explains path access under \"When a tool launch is refused by the host\"."))?;
            cstring(&Path::new("/").join(inside))
        }).collect::<io::Result<Vec<_>>>()?;

        Ok(Plan {
            uid_map: format!("{uid} {uid} 1\n").into_bytes(),
            gid_map: format!("{gid} {gid} 1\n").into_bytes(),
            workdir: match project_view.or(self.workdir.as_deref()) {
                Some(dir) => Some(cstring(dir)?),
                None => None,
            },
            put_old: cstring(&newroot.join(".old-root"))?,
            proc_target: cstring(&newroot.join("proc"))?,
            project_source: cstring(&project_source)?,
            project_identity,
            project_target: cstring(&project_target)?,
            project_read_only: false,
            noexec: Vec::new(),
            automation: Vec::new(),
            automation_stages: Vec::new(),
            automation_read_only: Vec::new(),
            virtual_environment_read_only: false,
            runtime_prefix_read_only: false,
            marker: None,
            marker_links: Vec::new(),
            marker_resolutions: Vec::new(),
            alias_pins: Vec::new(),
            alias_entries: Vec::new(),
            absent_ancestors: Vec::new(),
            absent_places: Vec::new(),
            tmp: cstring(&newroot.join("tmp"))?,
            tmp_source: match &self.tmp_from {
                Some(dir) => Some(cstring(dir)?),
                None => None,
            },
            newroot: cstring(&newroot)?,
            binds,
            parallel_binds,
            control_mounts,
            evidence_tmp: None,
            tmp_held: None,
            tmp_dirs,
            tmp_files,
            dev_targets,
            clone_flags,
            limits: self.limits,
        })
    }

    fn prepare_tree(&self, newroot: &Path) -> io::Result<()> {
        self.prepare_tree_with_operator_memory(newroot, None)
    }

    fn prepare_tree_with_operator_memory(&self, newroot: &Path, operator_memory: Option<(&Path, Access)>) -> io::Result<()> {
        self.prepare_tree_with_project_view(newroot, operator_memory, None)
    }

    fn prepare_tree_with_project_view(&self, newroot: &Path, operator_memory: Option<(&Path, Access)>, project_view: Option<&Path>) -> io::Result<()> {
        let view = project_view.unwrap_or(&self.project_root);
        match self.project_at_own_path {
            true => std::fs::create_dir_all(
                newroot.join(view.strip_prefix("/").unwrap_or(view)),
            )?,
            false => std::fs::create_dir_all(newroot.join("project"))?,
        }
        if let Some(tmp) = &self.tmp_from {
            std::fs::create_dir_all(tmp)?;
        }
        if let Some((home, scratch_home)) = &self.home {
            let scratch = scratch_home.parent().ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
            crate::tools::beneath::make_parents(scratch, &scratch_home.join("entry"))?;
            let held_home = crate::tools::beneath::directory_beneath(scratch, scratch_home)?;
            let home_root = crate::tools::beneath::descriptor_path(&held_home);
            std::fs::create_dir_all(newroot.join(home.strip_prefix("/").unwrap_or(home)))?;
            let beneath = self
                .extra
                .iter()
                .map(|mount| (mount.source.clone(), mount.source.is_dir()))
                .chain(std::iter::once((view.to_path_buf(), true)));
            for (source, is_dir) in beneath {
                let Ok(inside) = source.strip_prefix(home) else {
                    continue;
                };
                if inside.as_os_str().is_empty() {
                    continue;
                }
                let point = home_root.join(inside);
                crate::tools::beneath::make_parents(&home_root, &point)?;
                let parent = crate::tools::beneath::directory_beneath(&home_root, point.parent().unwrap())?;
                let leaf = point.file_name().ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
                let named = crate::tools::beneath::descriptor_path(&parent).join(leaf);
                if is_dir {
                    match std::fs::create_dir(&named) {
                        Ok(()) => {},
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {},
                        Err(error) => return Err(error),
                    }
                    crate::tools::beneath::directory_beneath(&home_root, &point)?;
                } else {
                    let _opened = crate::storage::atomic::open_regular_for_write(std::fs::OpenOptions::new().write(true).create(true).truncate(false), libc::O_NOFOLLOW, &named)?;
                }
            }
        }
        std::fs::create_dir_all(newroot.join("tmp"))?;
        std::fs::create_dir_all(newroot.join("proc"))?;
        std::fs::create_dir_all(newroot.join("dev"))?;
        std::fs::create_dir_all(newroot.join(".old-root"))?;
        for node in ["null", "zero", "urandom"] {
            let path = newroot.join("dev").join(node);
            if !path.exists() {
                std::fs::write(&path, b"")?;
            }
        }
        for (named, mount, _) in self.resolved_mounts(operator_memory)? {
            let target = newroot.join(named.strip_prefix("/").unwrap_or(&named));
            if mount.source.is_dir() {
                std::fs::create_dir_all(&target)?;
            } else {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                if !target.exists() {
                    std::fs::write(&target, b"")?;
                }
            }
        }
        for (link, target) in system_symlinks() {
            let at = newroot.join(link.strip_prefix("/").unwrap_or(&link));
            if !at.exists() {
                std::os::unix::fs::symlink(&target, &at)?;
            }
        }
        Ok(())
    }
}

pub(super) unsafe fn write_file(path: *const libc::c_char, bytes: &[u8]) -> bool {
    let fd = unsafe { libc::open(path, libc::O_WRONLY) };
    if fd < 0 {
        return false;
    }
    let wrote = unsafe { libc::write(fd, bytes.as_ptr() as *const libc::c_void, bytes.len()) };
    unsafe { libc::close(fd) };
    wrote == bytes.len() as isize
}

unsafe fn close_inherited_descriptors() {
    let rc = unsafe { libc::syscall(libc::SYS_close_range, 3, libc::c_uint::MAX, 0) };
    if rc == 0 {
        return;
    }
    let mut limit = libc::rlimit {
        rlim_cur: 1024,
        rlim_max: 1024,
    };
    unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) };
    let top = limit.rlim_cur.min(65536) as libc::c_int;
    for fd in 3..top {
        unsafe { libc::close(fd) };
    }
}

const UID_MAP: &[u8] = b"/proc/self/uid_map\0";
const GID_MAP: &[u8] = b"/proc/self/gid_map\0";
const SETGROUPS: &[u8] = b"/proc/self/setgroups\0";
const SLASH: &[u8] = b"/\0";
const PROJECT: &[u8] = b"/project\0";
const PROC_FS: &[u8] = b"proc\0";
const TMPFS: &[u8] = b"tmpfs\0";

#[derive(Clone, Copy, PartialEq, Eq)]
enum PassOn {
    ExitCode,
    Signal,
}

fn set_parent_death_signal(signal: libc::c_int) -> io::Result<()> {
    // SAFETY: this prctl uses integer arguments and no pointers.
    if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, signal as libc::c_ulong, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}


// SAFETY: Runs between `fork` and `exec` after the caller unshared a PID namespace.
// Only async-signal-safe calls are made. In the parent the call never returns:
// it waits for the process that will become the tool and leaves with that
// process's status. In the child it returns, and the caller goes on to exec.
unsafe fn fork_into_the_namespace(pass_on: PassOn) -> io::Result<()> {
    unsafe {
        let pid = libc::fork();
        if pid < 0 {
            return Err(io::Error::last_os_error());
        }
        if pid == 0 {
            set_parent_death_signal(libc::SIGKILL)?;
            return Ok(());
        }
        close_inherited_descriptors();
        let mut status = 0;
        while libc::waitpid(pid, &mut status, 0) < 0 {
            if *libc::__errno_location() != libc::EINTR {
                libc::_exit(127);
            }
        }
        if libc::WIFEXITED(status) {
            libc::_exit(libc::WEXITSTATUS(status));
        }
        let signal = libc::WTERMSIG(status);
        if pass_on == PassOn::Signal {
            let mut none: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
            libc::signal(signal, libc::SIG_DFL);
            libc::kill(libc::getpid(), signal);
        }
        libc::_exit(128 + signal)
    }
}

fn mounted(rc: libc::c_int) -> io::Result<()> {
    match rc {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

unsafe fn check_bound_identity(target: *const libc::c_char, opened: &std::fs::File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: target is a prepared terminated path and both stat outputs remain live for their syscalls.
    unsafe {
        let mut held: libc::stat = std::mem::zeroed();
        let mut bound: libc::stat = std::mem::zeroed();
        if libc::fstat(opened.as_raw_fd(), &mut held) != 0 || libc::stat(target, &mut bound) != 0 {
            return Err(io::Error::last_os_error());
        }
        if held.st_dev != bound.st_dev || held.st_ino != bound.st_ino {
            return Err(io::Error::from_raw_os_error(libc::EXDEV));
        }
        Ok(())
    }
}

fn mount_stage(result: io::Result<()>, stage: &'static [u8]) -> io::Result<()> {
    if result.is_err() {
        // SAFETY: stage is a static byte slice and write uses its live bounds after fork.
        unsafe { libc::write(libc::STDERR_FILENO, stage.as_ptr().cast(), stage.len()); }
    }
    result
}

fn validate_automation_stages(plan: &Plan) -> io::Result<()> {
    let final_stage = plan.binds.len().checked_add(if plan.evidence_tmp.is_some() { 2 } else { 1 });
    if plan.automation.len() != plan.automation_stages.len()
        || plan.automation.len() != plan.automation_read_only.len()
        || final_stage.is_none_or(|last| plan.automation_stages.iter().any(|stage| *stage > last)
            || plan.marker_links.iter().any(|link| link.stage > last)
            || plan.absent_ancestors.iter().any(|(_, _, _, stage)| *stage > last)
            || plan.absent_places.iter().any(|(_, _, _, _, stage)| *stage > last)) {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    Ok(())
}

fn automation_alias_error(path: &Path, why: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("Git automation aliases at {} could not be protected: {why}. The operator must stop repository writers, restore directory access, remove redundant links, reduce the protected tree's breadth or depth, or narrow the writable grant before retrying.", path.display()))
}

fn walk_automation_aliases(
    path: &Path, opened: std::fs::File, remaining: &mut usize, depth: usize,
    devices: Option<&std::collections::BTreeSet<u64>>,
    visit: &mut impl FnMut(&Path, &std::fs::File, &std::fs::Metadata) -> io::Result<()>,
) -> io::Result<()> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    if *remaining == 0 { return Err(automation_alias_error(path, "the 262144-entry census budget was exhausted")); }
    *remaining -= 1;
    let metadata = opened.metadata().map_err(|why| automation_alias_error(path, why))?;
    if !metadata.is_dir() && devices.is_some_and(|devices| !devices.contains(&metadata.dev())) { return Ok(()); }
    visit(path, &opened, &metadata)?;
    if !metadata.is_dir() { return Ok(()); }
    let mut entries = std::fs::read_dir(format!("/proc/self/fd/{}", opened.as_raw_fd())).map_err(|why| automation_alias_error(path, why))?;
    if depth >= 128 {
        return match entries.next() {
            None => Ok(()),
            Some(_) => Err(automation_alias_error(path, "the 128-level census depth limit was reached before the directory was inventoried")),
        };
    }
    let mut folders = Vec::new();
    for entry in entries {
        if *remaining == 0 { return Err(automation_alias_error(path, "the 262144-entry census budget was exhausted")); }
        let entry = entry.map_err(|why| automation_alias_error(path, why))?;
        let name = CString::new(entry.file_name().as_bytes())?;
        // SAFETY: the directory descriptor remains open and the child name is terminated.
        let fd = unsafe { libc::openat(opened.as_raw_fd(), name.as_ptr(), libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        if fd < 0 { return Err(automation_alias_error(&path.join(entry.file_name()), io::Error::last_os_error())); }
        // SAFETY: openat returned a new owned descriptor.
        let child = unsafe { std::fs::File::from_raw_fd(fd) };
        let metadata = child.metadata().map_err(|why| automation_alias_error(&path.join(entry.file_name()), why))?;
        if metadata.is_dir() {
            *remaining -= 1;
            folders.push(entry.file_name());
        } else {
            walk_automation_aliases(&path.join(entry.file_name()), child, remaining, depth + 1, devices, visit)?;
        }
    }
    for folder in folders {
        if *remaining == 0 { return Err(automation_alias_error(path, "the 262144-entry census budget was exhausted")); }
        let name = CString::new(folder.as_bytes())?;
        // SAFETY: the held parent and terminated child name remain valid for openat.
        let fd = unsafe { libc::openat(opened.as_raw_fd(), name.as_ptr(), libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        if fd < 0 { return Err(automation_alias_error(&path.join(&folder), io::Error::last_os_error())); }
        // SAFETY: openat returned a new owned descriptor.
        let child = unsafe { std::fs::File::from_raw_fd(fd) };
        walk_automation_aliases(&path.join(folder), child, remaining, depth + 1, devices, visit)?;
    }
    Ok(())
}

type AliasCensus = (std::collections::BTreeSet<PathBuf>, Vec<(std::fs::File, u64)>, Vec<(CString, Identity)>);

fn automation_hardlink_aliases(protected: &[PathBuf], writable: &[PathBuf]) -> io::Result<AliasCensus> {
    use std::os::unix::fs::MetadataExt;
    let open = |path: &Path| hold_path_entry(path).map_err(|why| automation_alias_error(path, why));
    let mut remaining = 262144;
    let mut files = std::collections::BTreeMap::new();
    let mut entries = std::collections::BTreeMap::new();
    let mut link_pins = std::collections::BTreeMap::new();
    for path in protected {
        walk_automation_aliases(path, open(path)?, &mut remaining, 0, None, &mut |path, opened, metadata| {
            if metadata.file_type().is_symlink() {
                let identity = (metadata.dev(), metadata.ino());
                entries.insert(path.to_path_buf(), identity);
                if let std::collections::btree_map::Entry::Vacant(slot) = link_pins.entry(identity) { slot.insert((opened.try_clone()?, metadata.nlink())); }
            }
            if metadata.is_file() && metadata.nlink() > 1 {
                files.entry((metadata.dev(), metadata.ino())).or_insert((opened.try_clone()?, metadata.nlink(), path.to_path_buf()));
            }
            Ok(())
        })?;
    }
    if files.is_empty() {
        let entries = entries.into_iter().map(|(path, identity)| Ok((cstring(&path)?, identity))).collect::<io::Result<_>>()?;
        return Ok((Default::default(), link_pins.into_values().collect(), entries));
    }
    let devices = files.keys().map(|(device, _)| *device).collect();
    let mut aliases = std::collections::BTreeSet::new();
    for (identity, (_, _, path)) in &files { aliases.insert(path.clone()); entries.insert(path.clone(), *identity); }
    let mut roots = writable.to_vec();
    roots.sort(); roots.dedup();
    let roots: Vec<_> = roots.iter().filter(|path| !roots.iter().any(|other| *path != other && path.starts_with(other))).cloned().collect();
    for path in roots {
        let opened = open(&path)?;
        walk_automation_aliases(&path, opened, &mut remaining, 0, Some(&devices), &mut |path, _, metadata| {
            let identity = (metadata.dev(), metadata.ino());
            if metadata.is_file() && files.contains_key(&identity) {
                if aliases.len() >= 128 && !aliases.contains(path) { return Err(automation_alias_error(path, "more than 128 actual protected alias paths were found")); }
                aliases.insert(path.to_path_buf()); entries.insert(path.to_path_buf(), identity);
            }
            Ok(())
        })?;
    }
    let pins = files.into_values().map(|(opened, links, _)| (opened, links)).chain(link_pins.into_values()).collect();
    let entries = entries.into_iter().map(|(path, identity)| Ok((cstring(&path)?, identity))).collect::<io::Result<_>>()?;
    Ok((aliases, pins, entries))
}

// SAFETY: All paths and held descriptors are prepared before fork; validation only invokes fstat and lstat.
unsafe fn validate_automation_aliases(plan: &Plan) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    unsafe {
        for (opened, links) in &plan.alias_pins {
            let mut found: libc::stat = std::mem::zeroed();
            if libc::fstat(opened.as_raw_fd(), &mut found) != 0 { return Err(io::Error::last_os_error()); }
            if found.st_nlink as u64 != *links { return Err(io::Error::from_raw_os_error(libc::ESTALE)); }
        }
        for (path, identity) in &plan.alias_entries {
            let mut found: libc::stat = std::mem::zeroed();
            if libc::lstat(path.as_ptr(), &mut found) != 0 { return Err(io::Error::last_os_error()); }
            if (found.st_dev as u64, found.st_ino as u64) != *identity { return Err(io::Error::from_raw_os_error(libc::ESTALE)); }
        }
    }
    Ok(())
}

fn hold_path_entry(path: &Path) -> io::Result<std::fs::File> {
    hold_path(path, true)
}

fn hold_path_following(path: &Path) -> io::Result<std::fs::File> {
    hold_path(path, false)
}

fn hold_path(path: &Path, no_follow: bool) -> io::Result<std::fs::File> {
    use std::os::fd::FromRawFd;
    let named = cstring(path)?;
    let flags = libc::O_PATH | libc::O_CLOEXEC | if no_follow { libc::O_NOFOLLOW } else { 0 };
    // SAFETY: the terminated name remains live; O_PATH grants metadata access only, with the caller's explicit final-link policy.
    let fd = unsafe { libc::open(named.as_ptr(), flags) };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    // SAFETY: open returned a new descriptor owned by this File.
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

fn marker_link_walk(path: &Path, links: &mut Vec<(PathBuf, std::fs::File)>) -> io::Result<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => { out.pop(); }
            std::path::Component::Normal(name) => {
                out.push(name);
                let opened = hold_path_entry(&out)?;
                let metadata = opened.metadata()?;
                if metadata.file_type().is_symlink() {
                    if links.len() >= 40 { return Err(io::Error::other("Git marker links exceeded the bounded 40-link walk. The operator must simplify the repository links and retry.")); }
                    let target = std::fs::read_link(&out)?;
                    let current = std::fs::symlink_metadata(&out)?;
                    if (current.dev(), current.ino()) != (metadata.dev(), metadata.ino()) { return Err(io::Error::other("Git marker links changed during preparation. The operator must restore stable repository links and retry.")); }
                    let next = if target.is_absolute() { target } else { out.parent().unwrap_or(Path::new("/")).join(target) };
                    links.push((out, opened));
                    out = marker_link_walk(&next, links)?;
                }
            }
            part => out.push(part.as_os_str()),
        }
    }
    Ok(out)
}

fn descriptor_path(fd: libc::c_int, output: &mut [u8; 64]) -> *const libc::c_char {
    let prefix = b"/proc/self/fd/";
    output[..prefix.len()].copy_from_slice(prefix);
    let mut digits = [0u8; 10];
    let mut value = fd as u32;
    let mut count = 0;
    loop {
        digits[count] = b'0' + (value % 10) as u8;
        count += 1;
        value /= 10;
        if value == 0 { break; }
    }
    for index in 0..count { output[prefix.len() + index] = digits[count - index - 1]; }
    output[prefix.len() + count] = 0;
    output.as_ptr().cast()
}

unsafe fn open_mount_target(path: &std::ffi::CStr) -> io::Result<libc::c_int> {
    // SAFETY: The terminated path is prepared before fork; this walk only opens and closes descriptors and reads stat buffers.
    unsafe {
        let mut current = libc::open(c"/".as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC);
        if current < 0 { return Err(io::Error::last_os_error()); }
        let bytes = path.to_bytes();
        if !bytes.starts_with(b"/") { libc::close(current); return Err(io::Error::from_raw_os_error(libc::EINVAL)); }
        for piece in bytes.split(|byte| *byte == b'/').filter(|piece| !piece.is_empty()) {
            if piece == b"." || piece == b".." || piece.len() >= 256 { libc::close(current); return Err(io::Error::from_raw_os_error(libc::EINVAL)); }
            let mut name = [0u8; 256];
            name[..piece.len()].copy_from_slice(piece);
            let next = libc::openat(current, name.as_ptr().cast(), libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC);
            libc::close(current);
            if next < 0 { return Err(io::Error::last_os_error()); }
            current = next;
            let mut state: libc::stat = std::mem::zeroed();
            if libc::fstat(current, &mut state) != 0 { let error = io::Error::last_os_error(); libc::close(current); return Err(error); }
            if state.st_nlink == 0 || state.st_mode & libc::S_IFMT == libc::S_IFLNK { libc::close(current); return Err(io::Error::from_raw_os_error(libc::ELOOP)); }
        }
        Ok(current)
    }
}

unsafe fn mount_parallel_profile(binding: &ParallelBind) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: All component strings and held descriptors are prepared before fork; only descriptor, mount and stat syscalls run here.
    unsafe {
        let mut parent = libc::open(c"/".as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC);
        if parent < 0 { return Err(io::Error::last_os_error()); }
        for (index, component) in binding.components.iter().enumerate() {
            let last = index + 1 == binding.components.len();
            let flags = libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC | if !last || binding.directory { libc::O_DIRECTORY } else { 0 };
            let next = libc::openat(parent, component.as_ptr(), flags);
            libc::close(parent);
            if next < 0 { return Err(io::Error::last_os_error()); }
            parent = next;
        }
        let target_fd = parent;
        let source_fd = match open_mount_target(&binding.source_path) {
            Ok(opened) => opened,
            Err(error) => { libc::close(target_fd); return Err(error); },
        };
        let result = (|| {
            let mut held: libc::stat = std::mem::zeroed();
            let mut target: libc::stat = std::mem::zeroed();
            let mut source: libc::stat = std::mem::zeroed();
            if libc::fstat(binding.destination.as_raw_fd(), &mut held) != 0 || libc::fstat(target_fd, &mut target) != 0 || libc::fstat(binding.source.as_raw_fd(), &mut source) != 0 { return Err(io::Error::last_os_error()); }
            let mut visible_source: libc::stat = std::mem::zeroed();
            if libc::fstat(source_fd, &mut visible_source) != 0 { return Err(io::Error::last_os_error()); }
            if visible_source.st_dev != source.st_dev || visible_source.st_ino != source.st_ino || visible_source.st_mode != source.st_mode || visible_source.st_nlink == 0 { return Err(io::Error::from_raw_os_error(libc::ESTALE)); }
            let kind = if binding.directory { libc::S_IFDIR } else { libc::S_IFREG };
            if held.st_nlink == 0 || target.st_nlink == 0 || source.st_nlink == 0 || target.st_dev != held.st_dev || target.st_ino != held.st_ino || target.st_mode & libc::S_IFMT != kind || source.st_mode & libc::S_IFMT != kind { return Err(io::Error::from_raw_os_error(libc::ESTALE)); }
            let mut source_path = [0u8; 64];
            let mut target_path = [0u8; 64];
            mounted(libc::mount(descriptor_path(source_fd, &mut source_path), descriptor_path(target_fd, &mut target_path), std::ptr::null(), libc::MS_BIND, std::ptr::null()))?;
            let mut bound: libc::stat = std::mem::zeroed();
            if libc::lstat(binding.target.as_ptr(), &mut bound) != 0 { return Err(io::Error::last_os_error()); }
            if bound.st_dev != source.st_dev || bound.st_ino != source.st_ino || bound.st_mode & libc::S_IFMT != kind { return Err(io::Error::from_raw_os_error(libc::ESTALE)); }
            let bound_fd = open_mount_target(&binding.target)?;
            let mut opened: libc::stat = std::mem::zeroed();
            let checked = if libc::fstat(bound_fd, &mut opened) != 0 { Err(io::Error::last_os_error()) }
                else if opened.st_dev != source.st_dev || opened.st_ino != source.st_ino || opened.st_mode & libc::S_IFMT != kind { Err(io::Error::from_raw_os_error(libc::ESTALE)) }
                else {
                    let mut bound_path = [0u8; 64];
                    make_readonly(descriptor_path(bound_fd, &mut bound_path))
                };
            libc::close(bound_fd);
            checked?;
            if libc::lstat(binding.target.as_ptr(), &mut bound) != 0 { return Err(io::Error::last_os_error()); }
            if bound.st_dev != source.st_dev || bound.st_ino != source.st_ino || bound.st_mode & libc::S_IFMT != kind { return Err(io::Error::from_raw_os_error(libc::ESTALE)); }
            Ok(())
        })();
        libc::close(source_fd);
        libc::close(target_fd);
        result
    }
}

// SAFETY: Paths and source descriptors are prepared before fork; only open, fstat, mount and close run here.
unsafe fn mount_marker_link(link: &MarkerLink) -> io::Result<()> {
    let target = &link.target;
    let opened = &link.projected;
    use std::os::fd::AsRawFd;
    unsafe {
        let target_fd = libc::open(target.as_ptr(), libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC);
        if target_fd < 0 { let error = io::Error::last_os_error(); libc::write(libc::STDERR_FILENO, link.diagnostic.as_ptr().cast(), link.diagnostic.len()); return mount_stage(Err(error), b"namespace Git marker destination open failed\n"); }
        let source_fd = libc::open(link.projected_path.as_ptr(), libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC);
        if source_fd < 0 { let error = io::Error::last_os_error(); libc::close(target_fd); return mount_stage(Err(error), b"namespace Git marker child source open failed\n"); }
        let result = (|| {
            let mut held: libc::stat = std::mem::zeroed();
            let mut source: libc::stat = std::mem::zeroed();
            let mut destination: libc::stat = std::mem::zeroed();
            let mut original: libc::stat = std::mem::zeroed();
            for (fd, state, label) in [(opened.as_raw_fd(), &mut held, b"namespace Git marker held projected fstat failed\n".as_slice()), (source_fd, &mut source, b"namespace Git marker child projected fstat failed\n".as_slice()), (link.original.as_raw_fd(), &mut original, b"namespace Git marker original fstat failed\n".as_slice()), (target_fd, &mut destination, b"namespace Git marker destination fstat failed\n".as_slice())] {
                if libc::fstat(fd, state) != 0 {
                    let error = io::Error::last_os_error();
                    libc::write(libc::STDERR_FILENO, label.as_ptr().cast(), label.len());
                    return Err(error);
                }
            }
            if held.st_nlink == 0 || held.st_mode & libc::S_IFMT != libc::S_IFLNK || held.st_dev != source.st_dev || held.st_ino != source.st_ino || held.st_nlink != source.st_nlink { return Err(io::Error::from_raw_os_error(libc::ESTALE)); }
            if source.st_nlink == 0 || original.st_nlink == 0 || destination.st_nlink == 0 || source.st_mode & libc::S_IFMT != libc::S_IFLNK || original.st_mode & libc::S_IFMT != libc::S_IFLNK || destination.st_mode & libc::S_IFMT != libc::S_IFLNK || original.st_dev != destination.st_dev || original.st_ino != destination.st_ino { return Err(io::Error::from_raw_os_error(libc::EXDEV)); }
            let mut source_path = [0u8; 64];
            let mut target_path = [0u8; 64];
            mount_stage(mounted(libc::mount(descriptor_path(source_fd, &mut source_path), descriptor_path(target_fd, &mut target_path), std::ptr::null(), libc::MS_BIND, std::ptr::null())), b"namespace Git marker descriptor bind failed\n")?;
            let mut bound: libc::stat = std::mem::zeroed();
            if libc::lstat(target.as_ptr(), &mut bound) != 0 { return mount_stage(Err(io::Error::last_os_error()), b"namespace Git marker post-bind lstat failed\n"); }
            if bound.st_nlink == 0 || bound.st_mode & libc::S_IFMT != libc::S_IFLNK || bound.st_dev != source.st_dev || bound.st_ino != source.st_ino { return Err(io::Error::from_raw_os_error(libc::ESTALE)); }
            Ok(())
        })();
        libc::close(source_fd);
        libc::close(target_fd);
        if result.is_err() { libc::write(libc::STDERR_FILENO, link.diagnostic.as_ptr().cast(), link.diagnostic.len()); }
        result
    }
}

// SAFETY: Mount strings and identity descriptors are prepared before fork; this stage only invokes mount and identity syscalls.
unsafe fn mount_automation_stage(plan: &Plan, stage: usize) -> io::Result<()> {
    let none = std::ptr::null();
    unsafe {
        mount_stage(validate_automation_aliases(plan), b"namespace Git automation aliases changed; the operator must stop repository writers and retry\n")?;
        for (source, target, opened, at) in &plan.absent_ancestors {
            if *at != stage { continue; }
            mount_stage(mounted(libc::mount(source.as_ptr(), target.as_ptr(), none, libc::MS_BIND, std::ptr::null())), b"namespace absent configuration ancestor bind failed; the operator must restore stable configuration directories and retry\n")?;
            mount_stage(check_bound_identity(target.as_ptr(), opened), b"namespace absent configuration ancestor changed; the operator must restore stable configuration directories and retry\n")?;
        }
        for read_only_pass in [false, true] {
            for (((source, target, opened), at), read_only) in plan.automation.iter().zip(&plan.automation_stages).zip(&plan.automation_read_only) {
                if *at != stage || *read_only != read_only_pass { continue; }
                mount_stage(mounted(libc::mount(source.as_ptr(), target.as_ptr(), none, libc::MS_BIND | libc::MS_REC, std::ptr::null())), b"namespace automation bind failed; the operator must inspect the mount sources and retry\n")?;
                mount_stage(check_bound_identity(target.as_ptr(), opened), b"namespace automation identity changed; the operator must restore stable repository paths and retry\n")?;
                if *read_only { mount_stage(make_readonly(target.as_ptr()), b"namespace declared or automation recursive readonly failed; the operator must inspect the mount sources and retry\n")?; }
                if plan.project_read_only { mount_stage(make_noexec(target.as_ptr()), b"namespace automation or declared recursive noexec failed; the operator must inspect the mount sources and retry\n")?; }
            }
        }
        for link in &plan.marker_links {
            if link.stage == stage { mount_stage(mount_marker_link(link), b"namespace Git marker link changed; the operator must restore stable repository links and retry\n")?; }
        }
        for (_, target, missing, opened, at) in &plan.absent_places {
            if *at != stage { continue; }
            mount_stage(check_bound_identity(target.as_ptr(), opened), b"namespace absent configuration parent changed; the operator must review its configuration and retry\n")?;
            mount_stage(configuration_child_is_absent(opened, missing), b"namespace absent configuration appeared; the operator must review its content and retry\n")?;
        }
    }
    Ok(())
}

// SAFETY: Runs between `fork` and `exec` inside a fresh mount and PID namespace the
// caller may administer. Every string it reads was allocated before the fork
// and lives in `plan`. Only async-signal-safe calls are made.
unsafe fn build_the_tree(plan: &Plan) -> io::Result<()> {
    mount_stage(validate_automation_stages(plan), b"namespace automation stage plan is inconsistent; the Resolute maintainer must repair the launcher before the operator retries\n")?;
    let slash = SLASH.as_ptr() as *const libc::c_char;
    let none = std::ptr::null();
    unsafe {
        mount_stage(mounted(libc::mount(none, slash, none, libc::MS_REC | libc::MS_PRIVATE, std::ptr::null())), b"namespace private propagation failed; the operator must inspect the mount sources and retry\n")?;
        mount_stage(mounted(libc::mount(
            plan.newroot.as_ptr(),
            plan.newroot.as_ptr(),
            none,
            libc::MS_BIND | libc::MS_REC,
            std::ptr::null(),
        )), b"namespace root bind failed; the operator must inspect the mount sources and retry\n")?;
        match &plan.tmp_source {
            Some(source) => mount_stage(mounted(libc::mount(
                source.as_ptr(),
                plan.tmp.as_ptr(),
                none,
                libc::MS_BIND | libc::MS_REC,
                std::ptr::null(),
            )), b"namespace session tmp bind failed; the operator must inspect the mount sources and retry\n")?,
            None => mount_stage(mounted(libc::mount(
                TMPFS.as_ptr() as *const libc::c_char,
                plan.tmp.as_ptr(),
                TMPFS.as_ptr() as *const libc::c_char,
                0,
                std::ptr::null(),
            )), b"namespace tmpfs failed; the operator must inspect the mount sources and retry\n")?,
        }
        if let Some(opened) = &plan.tmp_held {
            mount_stage(check_bound_identity(plan.tmp.as_ptr(), opened), b"namespace session tmp identity changed; the operator must restore its directory or start a fresh session\n")?;
        }
        mount_stage(prepare_temporary_mountpoints(plan), b"namespace temporary mount targets changed; the operator must stop temporary writers, remove conflicting links or grants, and retry with fresh scratch\n")?;
        mount_automation_stage(plan, 0)?;
        mount_stage(mounted(libc::mount(
            PROC_FS.as_ptr() as *const libc::c_char,
            plan.proc_target.as_ptr(),
            PROC_FS.as_ptr() as *const libc::c_char,
            libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
            std::ptr::null(),
        )), b"namespace proc failed; the operator must inspect the mount sources and retry\n")?;
        for (source, target) in &plan.dev_targets {
            mount_stage(mounted(libc::mount(source.as_ptr(), target.as_ptr(), none, libc::MS_BIND, std::ptr::null())), b"namespace device bind failed; the operator must inspect the mount sources and retry\n")?;
        }
        for (index, (source, target, read_only, identity)) in plan.binds.iter().enumerate() {
            let target_fd = open_mount_target(target).inspect_err(|_| {
                let diagnostic = b"namespace declared target changed; the operator must remove conflicting links or start a new session\n";
                libc::write(libc::STDERR_FILENO, diagnostic.as_ptr().cast(), diagnostic.len());
            })?;
            let mut target_path = [0u8; 64];
            let bound = mounted(libc::mount(source.as_ptr(), descriptor_path(target_fd, &mut target_path), none, libc::MS_BIND | libc::MS_REC, std::ptr::null()));
            libc::close(target_fd);
            mount_stage(bound, b"namespace declared bind failed; the operator must inspect the mount sources and retry\n")?;
            if let Some((dev, ino)) = identity {
                let mut bound: libc::stat = std::mem::zeroed();
                if libc::stat(target.as_ptr(), &mut bound) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if bound.st_dev as u64 != *dev || bound.st_ino as u64 != *ino {
                    return Err(io::Error::from_raw_os_error(libc::EXDEV));
                }
            }
            if *read_only { mount_stage(make_readonly(target.as_ptr()), b"namespace declared or automation recursive readonly failed; the operator must inspect the mount sources and retry\n")?; }
            mount_automation_stage(plan, index + 1)?;
        }
        mount_stage(mounted(libc::mount(
            plan.project_source.as_ptr(),
            plan.project_target.as_ptr(),
            none,
            libc::MS_BIND | libc::MS_REC,
            std::ptr::null(),
        )), b"namespace project bind failed; the operator must inspect the mount sources and retry\n")?;
        let mut bound: libc::stat = std::mem::zeroed();
        if libc::stat(plan.project_target.as_ptr(), &mut bound) != 0 { return Err(io::Error::last_os_error()); }
        if Some((bound.st_dev as u64, bound.st_ino as u64)) != plan.project_identity {
            return Err(io::Error::from_raw_os_error(libc::EXDEV));
        }
        if let Some((source, target, opened, read_only)) = &plan.marker {
            mount_stage(mounted(libc::mount(source.as_ptr(), target.as_ptr(), none, libc::MS_BIND | libc::MS_REC, std::ptr::null())), b"namespace Git marker bind failed; the operator must inspect the repository marker and retry\n")?;
            mount_stage(check_bound_identity(target.as_ptr(), opened), b"namespace Git marker identity changed; the operator must restore the original repository marker and retry\n")?;
            if *read_only { mount_stage(make_readonly(target.as_ptr()), b"namespace Git marker readonly failed; the operator must inspect the repository marker and retry\n")?; }
        }
        mount_automation_stage(plan, plan.binds.len() + 1)?;
        for binding in &plan.parallel_binds { mount_stage(mount_parallel_profile(binding), b"namespace GNU parallel profile bind changed; the operator must stop home writers or start a new session\n")?; }
        if plan.project_read_only {
            mount_stage(make_readonly(plan.project_target.as_ptr()), b"namespace project recursive readonly failed; the operator must inspect the mount sources and retry\n")?;
            mount_stage(make_noexec(plan.project_target.as_ptr()), b"namespace project recursive noexec failed; the operator must inspect the mount sources and retry\n")?;
            mount_stage(make_readonly(plan.tmp.as_ptr()), b"namespace session tmp recursive readonly failed; the operator must restore session isolation and retry\n")?;
            mount_stage(make_noexec(plan.tmp.as_ptr()), b"namespace tmp recursive noexec failed; the operator must inspect the mount sources and retry\n")?;
            for target in &plan.noexec { mount_stage(make_noexec(target.as_ptr()), b"namespace automation or declared recursive noexec failed; the operator must inspect the mount sources and retry\n")?; }
        }
        if let Some((source, target)) = &plan.evidence_tmp {
            mount_stage(mounted(libc::mount(source.as_ptr(), target.as_ptr(), none, libc::MS_BIND | libc::MS_REC, std::ptr::null())), b"namespace Evidence TMPDIR bind failed; the operator must restore scratch isolation and retry\n")?;
            mount_stage(make_noexec(target.as_ptr()), b"namespace Evidence TMPDIR recursive noexec failed; the operator must restore scratch isolation and retry\n")?;
            mount_automation_stage(plan, plan.binds.len() + 2)?;
        }
        for (source, _, missing, opened, _) in &plan.absent_places {
            mount_stage(check_bound_identity(source.as_ptr(), opened), b"namespace absent configuration parent changed; the operator must review its configuration and retry\n")?;
            mount_stage(configuration_child_is_absent(opened, missing), b"namespace absent configuration appeared; the operator must review its content and retry\n")?;
        }
        if libc::syscall(libc::SYS_pivot_root, plan.newroot.as_ptr(), plan.put_old.as_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        if libc::chdir(slash) != 0 {
            return Err(io::Error::last_os_error());
        }
        let old = b"/.old-root\0";
        if libc::umount2(old.as_ptr() as *const libc::c_char, libc::MNT_DETACH) != 0 {
            return Err(io::Error::last_os_error());
        }
        let into = match &plan.workdir {
            Some(dir) => dir.as_ptr(),
            None => PROJECT.as_ptr() as *const libc::c_char,
        };
        if libc::chdir(into) != 0 {
            return Err(io::Error::last_os_error());
        }
        for (target, held) in &plan.marker_resolutions {
            mount_stage(check_bound_identity(target.as_ptr(), held), b"namespace Git marker resolution changed; the operator must restore stable repository metadata and retry\n")?;
        }
        protect_control_mounts(&plan.control_mounts)?;
    }
    Ok(())
}

pub(crate) struct ProcessTree {
    new_user: bool,
    control_mounts: Vec<CString>,
    uid_map: Vec<u8>,
    gid_map: Vec<u8>,
}

impl ProcessTree {
    pub(crate) fn prepared(new_user: bool) -> io::Result<Self> {
        // SAFETY: getuid and getgid take no pointers and cannot fail.
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
        let control_mounts = super::cgroup::control_mounts()?.iter().map(|path| cstring(path)).collect::<io::Result<Vec<_>>>()?;
        Ok(Self { new_user, control_mounts, uid_map: format!("{uid} {uid} 1\n").into_bytes(), gid_map: format!("{gid} {gid} 1\n").into_bytes() })
    }

    // SAFETY: Runs between fork and exec after any network namespace was entered.
    // The mapping bytes were prepared before fork; only syscalls run here.
    pub(crate) unsafe fn enter_here(&self) -> io::Result<()> {
        unsafe {
            let flags = libc::CLONE_NEWNS | libc::CLONE_NEWPID | libc::CLONE_NEWIPC | if self.new_user { libc::CLONE_NEWUSER } else { 0 };
            if libc::unshare(flags) != 0 { return Err(io::Error::last_os_error()); }
            if self.new_user {
                for (file, line) in [(SETGROUPS, &b"deny\n"[..]), (UID_MAP, &self.uid_map[..]), (GID_MAP, &self.gid_map[..])] {
                    if !write_file(file.as_ptr() as *const libc::c_char, line) { return Err(io::Error::last_os_error()); }
                }
            }
            fork_into_the_namespace(PassOn::Signal)?;
            mounted(libc::mount(std::ptr::null(), c"/".as_ptr(), std::ptr::null(), libc::MS_REC | libc::MS_PRIVATE, std::ptr::null()))?;
            mounted(libc::mount(c"proc".as_ptr(), c"/proc".as_ptr(), c"proc".as_ptr(), libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC, std::ptr::null()))?;
            protect_control_mounts(&self.control_mounts)?;
            drop_capabilities()
        }
    }
}

// SAFETY: Runs in a private mount namespace before dropping capabilities or installing the filter.
// Every target was prepared before fork; only syscalls run here.
unsafe fn protect_control_mounts(targets: &[CString]) -> io::Result<()> {
    unsafe {
        for target in targets {
            mounted(libc::mount(target.as_ptr(), target.as_ptr(), std::ptr::null(), libc::MS_BIND | libc::MS_REC, std::ptr::null()))?;
            make_readonly(target.as_ptr())?;
        }
    }
    Ok(())
}

fn unsafe_session_tmp_entry(root: &Path, opened: &std::fs::File) -> Option<PathBuf> {
    fn walk(opened: &std::fs::File, path: &Path, depth: usize, remaining: &mut usize) -> Option<PathBuf> {
        use std::os::fd::AsRawFd;
        if depth > 64 || *remaining == 0 { return Some(path.to_path_buf()); }
        *remaining -= 1;
        match opened.metadata() { Ok(metadata) if metadata.is_dir() => {}, _ => return Some(path.to_path_buf()) }
        let held = PathBuf::from(format!("/proc/self/fd/{}", opened.as_raw_fd()));
        let entries = match std::fs::read_dir(&held) { Ok(entries) => entries, Err(_) => return Some(path.to_path_buf()) };
        for entry in entries {
            let entry = match entry { Ok(entry) => entry, Err(_) => return Some(path.to_path_buf()) };
            let named = path.join(entry.file_name());
            let source = held.join(entry.file_name());
            if *remaining == 0 { return Some(named); }
            *remaining -= 1;
            match std::fs::symlink_metadata(&source) {
                Ok(metadata) if metadata.is_dir() => {
                    let child = match hold_path_entry(&source) {
                        Ok(child) => child,
                        Err(_) => return Some(named),
                    };
                    if let Some(found) = walk(&child, &named, depth + 1, remaining) { return Some(found); }
                },
                Ok(metadata) if metadata.is_file() => {},
                _ => return Some(named),
            }
        }
        None
    }
    walk(opened, root, 0, &mut 4096)
}

pub struct ToolTree {
    plan: Plan,
}

pub(crate) struct ToolLaunch {
    pub read_only: bool,
    pub protect_git_automation: bool,
    pub environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
}

const UNREAD_REPOSITORY_CONFIG: &str = "This project's Git configuration could not be read, so the project files it names cannot be held read-only for this tool, and nothing was run.";

fn unread_repository_config(unread: &crate::tools::paths::ConfigUnread) -> String {
    match unread {
        crate::tools::paths::ConfigUnread::UnsafeRoute(_) => format!("{} Its automation could not be held read-only and nothing was run. Then retry.", unread.cause_and_fix()),
        _ => format!("{UNREAD_REPOSITORY_CONFIG} {} Then retry.", unread.cause_and_fix()),
    }
}

#[cfg(test)]
type AutomationOpenHook = Box<dyn FnOnce()>;

#[cfg(test)]
thread_local! { static BEFORE_AUTOMATION_OPEN: std::cell::RefCell<Option<AutomationOpenHook>> = const { std::cell::RefCell::new(None) }; }

#[cfg(test)]
thread_local! { static AFTER_EVIDENCE_TMP_SCAN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) }; }

#[cfg(test)]
pub(crate) struct AfterEvidenceTmpScan(Option<Box<dyn FnOnce()>>);

#[cfg(test)]
pub(crate) fn after_evidence_tmp_scan_scoped(run: impl FnOnce() + 'static) -> AfterEvidenceTmpScan {
    AfterEvidenceTmpScan(AFTER_EVIDENCE_TMP_SCAN.with(|held| held.replace(Some(Box::new(run)))))
}

#[cfg(test)]
impl Drop for AfterEvidenceTmpScan {
    fn drop(&mut self) { AFTER_EVIDENCE_TMP_SCAN.with(|held| held.replace(self.0.take())); }
}

struct AbsentConfigurationPlace {
    parent: PathBuf,
    opened: std::fs::File,
    first_missing: CString,
    suffix: PathBuf,
}

fn configuration_child_is_absent(opened: &std::fs::File, missing: &CString) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let mut found = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstatat writes to the supplied stat buffer and reads the held directory and terminated name.
    let result = unsafe { libc::fstatat(opened.as_raw_fd(), missing.as_ptr(), found.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
    if result != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT) { Ok(()) }
    else if result == 0 { Err(io::Error::from_raw_os_error(libc::EEXIST)) }
    else { Err(io::Error::last_os_error()) }
}

fn absent_configuration_place(path: &Path) -> io::Result<Option<AbsentConfigurationPlace>> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::OpenOptionsExt;
    if !path.is_absolute() { return Err(io::Error::from_raw_os_error(libc::EINVAL)); }
    let parts: Vec<_> = path.components().filter_map(|part| match part { std::path::Component::Normal(name) => Some(Ok(name)), std::path::Component::RootDir => None, _ => Some(Err(io::Error::from_raw_os_error(libc::EINVAL))) }).collect::<io::Result<_>>()?;
    if parts.len() > 64 { return Err(io::Error::from_raw_os_error(libc::ELOOP)); }
    let mut opened = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW).open("/")?;
    let mut parent = PathBuf::from("/");
    for (at, name) in parts.iter().enumerate() {
        let name = cstring(Path::new(name))?;
        // SAFETY: openat reads a held directory descriptor and terminated component; its returned descriptor is owned below.
        let raw = unsafe { libc::openat(opened.as_raw_fd(), name.as_ptr(), libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW) };
        if raw < 0 {
            let why = io::Error::last_os_error();
            if why.raw_os_error() != Some(libc::ENOENT) { return Err(why); }
            let suffix = parts[at..].iter().collect::<PathBuf>();
            configuration_child_is_absent(&opened, &name)?;
            return Ok(Some(AbsentConfigurationPlace { parent, opened, first_missing: name, suffix }));
        }
        // SAFETY: raw is the newly opened descriptor and has no other owner.
        let next = unsafe { std::fs::File::from_raw_fd(raw) };
        let metadata = next.metadata()?;
        if metadata.file_type().is_symlink() { return Err(io::Error::from_raw_os_error(libc::ELOOP)); }
        if at + 1 != parts.len() && !metadata.is_dir() { return Err(io::Error::from_raw_os_error(libc::ENOTDIR)); }
        parent.push(parts[at]);
        opened = next;
    }
    Ok(None)
}

fn prepare_automation_file(target: &Path) -> io::Result<()> {
    let _ = crate::storage::atomic::open_regular_for_write(std::fs::OpenOptions::new().write(true).create(true), libc::O_NOFOLLOW, target)?;
    Ok(())
}

impl ToolTree {
    pub fn prepared_for(
        cwd: &Path,
        scratch: &Path,
        new_user: bool,
        declared: &[Mount],
    ) -> io::Result<ToolTree> {
        Self::prepared_for_with_operator_memory(cwd, scratch, new_user, declared, None)
    }

    pub(crate) fn prepared_for_with_operator_memory(
        cwd: &Path,
        scratch: &Path,
        new_user: bool,
        declared: &[Mount],
        operator_memory: Option<&Mount>,
    ) -> io::Result<ToolTree> {
        Self::prepared_for_with_access(cwd, scratch, new_user, declared, operator_memory, false, true)
    }

    pub(crate) fn prepared_for_with_access(cwd: &Path, scratch: &Path, new_user: bool, declared: &[Mount], operator_memory: Option<&Mount>, read_only: bool, protect_git_automation: bool) -> io::Result<ToolTree> {
        let environment = super::environment::given_to_a_tool(&super::environment::pass_through_for(Some(cwd)));
        Self::prepared_for_with_environment(cwd, scratch, new_user, declared, operator_memory, ToolLaunch { read_only, protect_git_automation, environment })
    }

    pub(crate) fn prepared_for_with_environment(cwd: &Path, scratch: &Path, new_user: bool, declared: &[Mount], operator_memory: Option<&Mount>, launch: ToolLaunch) -> io::Result<ToolTree> {
        let ToolLaunch { read_only, protect_git_automation, environment } = launch;
        if !read_only {
            for mount in declared.iter().filter(|mount| mount.access == Access::ReadWrite) {
                let opened = mount.open_for_grant()?;
                let source = std::fs::read_link(format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(&opened)))?;
                reject_writable_fetch_settings(&source)?;
            }
        }
        let canonical_cwd = cwd.canonicalize().map_err(|error| io::Error::new(error.kind(), format!("Tool working directory {} could not be resolved: {error}. The operator must restore an accessible project directory and stable links before retrying.", cwd.display())))?;
        let absolute_cwd = std::path::absolute(cwd).map_err(|error| io::Error::new(error.kind(), format!("Tool working directory {} could not be made absolute: {error}. The operator must restore an accessible project directory before retrying.", cwd.display())))?;
        let mut spelled_cwd = PathBuf::new();
        for part in absolute_cwd.components() {
            match part {
                std::path::Component::ParentDir => { spelled_cwd.pop(); }
                std::path::Component::CurDir => {}
                part => spelled_cwd.push(part.as_os_str()),
            }
        }
        if spelled_cwd == Path::new("/") { spelled_cwd = canonical_cwd.clone(); }
        let cwd = canonical_cwd.as_path();
        let operator_memory = operator_memory.map(|mount| (mount.source.as_path(), mount.access));
        let mut sandbox = Sandbox::for_session_tool(cwd, scratch, declared);
        if environment.iter().any(|(name, value)| name == "HOME" && Path::new(value) == scratch.join("home")) {
            sandbox.home = Some((scratch.join("home"), scratch.join("home")));
        }
        sandbox.parallel_environment = environment;
        let mut session_tmp = read_only.then(super::netns::opened_evidence_session_tmp).transpose()?;
        if let Some((mount, opened)) = &session_tmp {
            if let Some(found) = unsafe_session_tmp_entry(&mount.source, opened) {
                let named = Path::new("/tmp").join(found.strip_prefix(&mount.source).unwrap_or(Path::new("")));
                super::netns::note_evidence_tmp_is_fresh(&named);
                session_tmp = None;
            } else {
                sandbox.tmp_from = Some(mount.source.clone());
            }
        }
        #[cfg(test)]
        if read_only && let Some(run) = AFTER_EVIDENCE_TMP_SCAN.with(|held| held.take()) { run(); }
        if read_only { for mount in &mut sandbox.extra { mount.access = Access::ReadOnly; } }
        let mut plan = sandbox.plan_with_project_view(operator_memory, Some(&spelled_cwd), !read_only)?;
        plan.project_read_only = read_only;
        plan.tmp_held = session_tmp.map(|(_, opened)| opened);
        if protect_git_automation {
            use std::os::unix::ffi::OsStrExt;
            use std::os::unix::fs::MetadataExt;
            let writable_roots: Vec<_> = std::iter::once(cwd.to_path_buf()).chain(declared.iter().filter(|mount| mount.access == Access::ReadWrite).filter_map(|mount| mount.source.canonicalize().ok())).collect();
            if let Some(marker) = crate::tools::paths::git_marker_with_writable_roots(cwd, &writable_roots)?
                && std::fs::symlink_metadata(&marker)?.file_type().is_symlink()
                && let Some(repository) = marker.parent().filter(|repository| *repository != cwd)
                && let Some(alias) = spelled_cwd.ancestors().find(|ancestor| ancestor.canonicalize().is_ok_and(|resolved| resolved == repository))
            {
                let already_granted = plan.binds.iter().any(|(source, _, readonly, _)| !*readonly && repository.starts_with(Path::new(std::ffi::OsStr::from_bytes(source.to_bytes()))));
                let borrowed = crate::tools::paths::the_enclosing_repository(cwd).iter().any(|mount| mount.source.as_path() == repository && mount.access == Access::ReadOnly);
                if already_granted || borrowed {
                    let root = PathBuf::from(std::ffi::OsStr::from_bytes(plan.newroot.as_bytes()));
                    let target = root.join(alias.strip_prefix("/").unwrap_or(alias));
                    let present = plan.binds.iter().any(|(source, held, _, _)| Path::new(std::ffi::OsStr::from_bytes(source.to_bytes())) == repository && Path::new(std::ffi::OsStr::from_bytes(held.to_bytes())) == target);
                    if !present {
                        if let Some(why) = super::protected::protected_place(repository) { return Err(io::Error::new(io::ErrorKind::PermissionDenied, why)); }
                        let metadata = std::fs::metadata(repository)?;
                        std::fs::create_dir_all(&target)?;
                        plan.binds.push((cstring(repository)?, cstring(&target)?, read_only || !already_granted, Some((metadata.dev(), metadata.ino()))));
                        for control in super::cgroup::control_mounts()? {
                            let clipped = if let Ok(inside) = control.strip_prefix(repository) { Some(target.join(inside)) }
                                else if repository.starts_with(&control) { Some(target.clone()) } else { None };
                            if let Some(clipped) = clipped {
                                let inside = Path::new("/").join(clipped.strip_prefix(&root).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?);
                                let inside = cstring(&inside)?;
                                if !plan.control_mounts.contains(&inside) { plan.control_mounts.push(inside); }
                            }
                        }
                    }
                }
            }
        }

        if read_only {
            use std::os::unix::ffi::OsStrExt;
            for (source, target, _, _) in &plan.binds {
                let covered_by_project = Path::new(std::ffi::OsStr::from_bytes(target.to_bytes())).starts_with(Path::new(std::ffi::OsStr::from_bytes(plan.project_target.to_bytes())));
                if !covered_by_project && !system_paths().iter().any(|root| Path::new(std::ffi::OsStr::from_bytes(source.to_bytes())).starts_with(root)) { plan.noexec.push(target.clone()); }
            }
        }

        plan.clone_flags = libc::CLONE_NEWNS | libc::CLONE_NEWPID | libc::CLONE_NEWIPC;
        if new_user {
            plan.clone_flags |= libc::CLONE_NEWUSER;
        }
        let root = PathBuf::from(String::from_utf8_lossy(plan.newroot.as_bytes()).into_owned());
        let project_target = root.join(spelled_cwd.strip_prefix("/").unwrap_or(&spelled_cwd));
        let project_view_of = |source: &Path| source.strip_prefix(cwd).map(|inside| project_target.join(inside))
            .unwrap_or_else(|_| root.join(source.strip_prefix("/").unwrap_or(source)));
        sandbox.prepare_tree_with_project_view(&root, operator_memory, Some(&spelled_cwd))?;
        if read_only {
            let source = scratch.join("tmp");
            let target = root.join("run/resolute-tmp");
            std::fs::create_dir_all(&source)?;
            std::fs::create_dir_all(&target)?;
            plan.evidence_tmp = Some((cstring(&source)?, cstring(&target)?));
        }
        let mut visible_binds = vec![(cwd.to_path_buf(), project_target.clone(), plan.binds.len() + 1)];
        for (index, (source, target, _, _)) in plan.binds.iter().enumerate() {
            use std::os::unix::ffi::OsStrExt;
            visible_binds.push((PathBuf::from(std::ffi::OsStr::from_bytes(source.to_bytes())), PathBuf::from(std::ffi::OsStr::from_bytes(target.to_bytes())), index + 1));
        }
        for (source, target, stage) in plan.tmp_source.as_ref().map(|source| (source, &plan.tmp, 0)).into_iter()
            .chain(plan.evidence_tmp.as_ref().map(|(source, target)| (source, target, plan.binds.len() + 2))) {
            use std::os::unix::ffi::OsStrExt;
            let source = PathBuf::from(std::ffi::OsStr::from_bytes(source.to_bytes()));
            let source = source.canonicalize().map_err(|error| io::Error::new(error.kind(), format!("Tool temporary directory {} could not be resolved: {error}. The operator must restore an accessible temporary directory and stable links before retrying.", source.display())))?;
            let target = PathBuf::from(std::ffi::OsStr::from_bytes(target.to_bytes()));
            visible_binds.push((source, target, stage));
        }
        let visible_overlays = |protected: &Path, visible_binds: &[(PathBuf, PathBuf, usize)]| {
            let mut overlays = std::collections::BTreeSet::new();
            for (source, target, stage) in visible_binds {
                if let Ok(inside) = protected.strip_prefix(source) {
                    overlays.insert((protected.to_path_buf(), if inside.as_os_str().is_empty() { target.clone() } else { target.join(inside) }, *stage));
                } else if source.starts_with(protected) {
                    overlays.insert((source.clone(), target.clone(), *stage));
                }
            }
            overlays
        };
        let mut marker_overlays = Vec::new();
        let writable_roots: Vec<_> = std::iter::once(cwd.to_path_buf()).chain(declared.iter()
            .filter(|mount| mount.access == Access::ReadWrite)
            .filter_map(|mount| mount.source.canonicalize().ok())).collect();
        if protect_git_automation && let Some(marker) = crate::tools::paths::git_marker_with_writable_roots(cwd, &writable_roots)? {
            use std::os::fd::AsRawFd;
            use std::os::unix::fs::MetadataExt;
            (|| -> io::Result<()> {
                let mut marker_links = Vec::new();
                let marker_source = marker_link_walk(&marker, &mut marker_links)?;
                if marker_source != marker.canonicalize()? { return Err(io::Error::other("Git marker links changed during preparation. The operator must restore stable repository links and retry.")); }
                let opened = hold_path_entry(&marker_source)?;
                let metadata = opened.metadata()?;
                if !metadata.is_dir() && !metadata.is_file() {
                    return Err(io::Error::other("Git marker protection requires a regular file or directory without a symbolic link. The operator must restore a stable repository marker before retrying."));
                }
                if metadata.is_file() && metadata.nlink() == 0 {
                    return Err(io::Error::other("Git marker was unlinked while preparing protection. The operator must restore a stable marker and retry."));
                }
                let source = std::fs::read_link(format!("/proc/self/fd/{}", opened.as_raw_fd()))?;
                let current = std::fs::symlink_metadata(&marker_source)?;
                if source != marker.canonicalize()? || (current.dev(), current.ino()) != (metadata.dev(), metadata.ino()) {
                    return Err(io::Error::other("Git marker changed during protection preparation. The operator must restore the original repository marker before retrying."));
                }
                if let Some(why) = super::protected::protected_place(&source) { return Err(io::Error::new(io::ErrorKind::PermissionDenied, why)); }
                let target = project_view_of(&source);
                if metadata.is_dir() { std::fs::create_dir_all(&target)?; }
                else {
                    if let Some(parent) = target.parent() { std::fs::create_dir_all(parent)?; }
                    prepare_automation_file(&target)?;
                }
                if let Some((_, original)) = marker_links.into_iter().find(|(path, _)| path == &marker) {
                    let namespace_destination = Path::new("/").join(target.strip_prefix(&root).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?);
                    let synthetic = fresh_name_in(&root, "git-marker");
                    std::os::unix::fs::symlink(&namespace_destination, &synthetic)?;
                    let projected = hold_path_entry(&synthetic)?;
                    let mut views = std::collections::BTreeSet::new();
                    for (source, target, stage) in &visible_binds {
                        if let Ok(inside) = marker.strip_prefix(source) {
                            views.insert((if inside.as_os_str().is_empty() { target.clone() } else { target.join(inside) }, *stage));
                        }
                    }
                    for (target, stage) in views {
                        let namespace_target = Path::new("/").join(target.strip_prefix(&root).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?);
                        if !visible_binds.iter().any(|(_, later, at)| *at > stage && target.starts_with(later)) {
                            plan.marker_resolutions.push((cstring(&namespace_target)?, opened.try_clone()?));
                        }
                        plan.marker_links.push(MarkerLink { original:original.try_clone()?, projected:projected.try_clone()?, projected_path:cstring(&synthetic)?, target:cstring(&target)?, stage, diagnostic:format!("namespace Git marker view={:.512} stage={}\n", target.display(), stage).into_bytes() });
                    }
                }
                let writable_project = cwd;
                let declared_writable = declared.iter().any(|mount| mount.access == Access::ReadWrite
                    && mount.source.canonicalize().is_ok_and(|granted| source.starts_with(granted)));
                let read_only = read_only || metadata.is_file() || !(source.starts_with(writable_project) || declared_writable);
                marker_overlays.extend(visible_overlays(&source, &visible_binds).into_iter().filter(|(visible_source, visible, stage)| (read_only || visible_source == &source) && (visible != &target || *stage != plan.binds.len() + 1)).map(|view| (view, read_only)));
                plan.marker = Some((cstring(&source)?, cstring(&target)?, opened, read_only));
                visible_binds.push((source, target, plan.binds.len() + 1));
                Ok(())
            })().map_err(|error| io::Error::new(error.kind(), format!("Git marker {} could not be protected: {error}. The operator must restore this marker and its permissions, remove redundant links, and retry.", marker.display())))?;
        }
        let mut automation_writable_roots = if read_only { Vec::new() } else { writable_roots.clone() };
        for (source, _, stage) in &visible_binds {
            if (*stage == 0 && !read_only) || *stage == plan.binds.len() + 2 {
                automation_writable_roots.push(source.clone());
            }
        }
        let inventory = if protect_git_automation {
            match crate::tools::paths::git_automation_inventory_with_writable_roots_when_read(cwd, &automation_writable_roots) {
                Ok(inventory) => inventory,
                Err(unread @ crate::tools::paths::ConfigUnread::UnsafeRoute(_)) => return Err(io::Error::new(io::ErrorKind::PermissionDenied, unread_repository_config(&unread))),
                Err(_) if read_only => crate::tools::paths::intrinsic_git_automation_with_writable_roots(cwd, &automation_writable_roots),
                Err(unread) => return Err(io::Error::new(io::ErrorKind::PermissionDenied, unread_repository_config(&unread))),
            }
        } else {
            crate::tools::paths::GitAutomationInventory::fixed(Vec::new())
        };
        let expected_inventory_roots = inventory.roots.iter().cloned().collect::<std::collections::BTreeSet<_>>();
        let automation_roots = inventory.roots;
        let mut writable_views = Vec::new();
        if !read_only { writable_views.push(cwd.to_path_buf()); }
        for (source, _, readonly, _) in &plan.binds {
            use std::os::unix::ffi::OsStrExt;
            if !readonly { writable_views.push(PathBuf::from(std::ffi::OsStr::from_bytes(source.to_bytes()))); }
        }
        if !read_only && let Some(source) = &plan.tmp_source {
            use std::os::unix::ffi::OsStrExt;
            writable_views.push(PathBuf::from(std::ffi::OsStr::from_bytes(source.to_bytes())).canonicalize()?);
        }
        if let Some((source, _)) = &plan.evidence_tmp {
            use std::os::unix::ffi::OsStrExt;
            writable_views.push(PathBuf::from(std::ffi::OsStr::from_bytes(source.to_bytes())).canonicalize()?);
        }
        let mut existing_roots = Vec::new();
        let mut absent_protected_parents = Vec::new();
        let mut absent_ancestors = std::collections::BTreeSet::new();
        for source in automation_roots {
            if !writable_views.iter().any(|root| source.starts_with(root) || root.starts_with(&source)) {
                if let Ok(existing) = source.canonicalize() { existing_roots.push(existing); }
                continue;
            }
            let absent = absent_configuration_place(&source).map_err(|why| io::Error::new(why.kind(), format!("Git configuration place {} could not be inspected: {why}. The operator must restore stable, accessible configuration directories and retry, or explicitly approve the intended call.", source.display())))?;
            let Some(absent) = absent else {
                for (visible_source, visible_target, stage) in &visible_binds {
                    if source.starts_with(visible_source) {
                        for ancestor in source.ancestors().skip(1).take_while(|ancestor| *ancestor != visible_source && ancestor.starts_with(visible_source)) {
                            absent_ancestors.insert((ancestor.to_path_buf(), visible_target.join(ancestor.strip_prefix(visible_source).unwrap()), *stage));
                        }
                    }
                }
                existing_roots.push(source);
                continue;
            };
            let named = absent.parent.join(&absent.suffix);
            if !writable_views.iter().any(|root| named.starts_with(root)) { continue; }
            let writable_root = writable_views.contains(&absent.parent);
            let writable_root = writable_root || plan.marker.as_ref().is_some_and(|(source, _, _, readonly)| {
                use std::os::unix::ffi::OsStrExt;
                !readonly && Path::new(std::ffi::OsStr::from_bytes(source.to_bytes())) == absent.parent
            });
            if writable_root { return Err(io::Error::other(format!("Git configuration names absent place {}, whose nearest existing parent is a writable project or grant root. The operator must move this setting into a dedicated configuration directory, create and review its intended content before retrying, or explicitly approve the intended call.", named.display()))); }
            for (visible_source, visible_target, stage) in &visible_binds {
                if absent.parent.starts_with(visible_source) {
                    for ancestor in absent.parent.ancestors().skip(1).take_while(|ancestor| *ancestor != visible_source && ancestor.starts_with(visible_source)) {
                        absent_ancestors.insert((ancestor.to_path_buf(), visible_target.join(ancestor.strip_prefix(visible_source).unwrap()), *stage));
                    }
                }
            }
            for (source, target, stage) in visible_overlays(&absent.parent, &visible_binds) {
                if source == absent.parent { plan.absent_places.push((cstring(&source)?, cstring(&target)?, absent.first_missing.clone(), absent.opened.try_clone()?, stage)); }
            }
            configuration_child_is_absent(&absent.opened, &absent.first_missing)?;
            absent_protected_parents.push(absent.parent.clone());
            existing_roots.push(absent.parent);
        }
        for (source, target, stage) in absent_ancestors {
            use std::os::unix::fs::OpenOptionsExt;
            let opened = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW).open(&source).map_err(|why| io::Error::new(why.kind(), format!("Git configuration ancestor {} could not be pinned: {why}. The operator must restore stable accessible configuration directories before retrying.", source.display())))?;
            if !opened.metadata()?.is_dir() { return Err(io::Error::other("A Git configuration ancestor is no longer a directory. The operator must restore stable configuration directories before retrying.")); }
            std::fs::create_dir_all(&target)?;
            plan.absent_ancestors.push((cstring(&source)?, cstring(&target)?, opened, stage));
        }
        let mut protected_files = inventory.alias_targets;
        protected_files.retain(|source| existing_roots.contains(source));
        protected_files.extend(absent_protected_parents);
        if let Some((source, _, opened, _)) = &plan.marker {
            use std::os::unix::ffi::OsStrExt;
            if opened.metadata()?.is_file() { protected_files.push(PathBuf::from(std::ffi::OsStr::from_bytes(source.to_bytes()))); }
        }
        let mut alias_writable_roots = Vec::new();
        if !read_only { alias_writable_roots.push(cwd.to_path_buf()); }
        for (source, _, held_read_only, _) in &plan.binds {
            use std::os::unix::ffi::OsStrExt;
            if !*held_read_only { alias_writable_roots.push(PathBuf::from(std::ffi::OsStr::from_bytes(source.to_bytes()))); }
        }
        for (source, _, stage) in &visible_binds {
            if (*stage == 0 && !read_only) || *stage == plan.binds.len() + 2 { alias_writable_roots.push(source.clone()); }
        }
        let (aliases, pins, entries) = automation_hardlink_aliases(&protected_files, &alias_writable_roots)?;
        plan.alias_pins = pins;
        plan.alias_entries = entries;
        if protect_git_automation && !read_only && !plan.alias_entries.is_empty() {
            let checked_inventory = crate::tools::paths::git_automation_inventory_with_writable_roots_when_read(cwd, &automation_writable_roots)
                .map_err(|unread| io::Error::new(io::ErrorKind::PermissionDenied, unread_repository_config(&unread)))?;
            if checked_inventory.roots.into_iter().collect::<std::collections::BTreeSet<_>>() != expected_inventory_roots {
                return Err(io::Error::other("Git automation routes changed during preparation. The operator must stop repository writers, inspect the configured links and retry."));
            }
        }
        let mut automation_overlays: std::collections::BTreeMap<_, bool> = existing_roots.iter().chain(aliases.iter()).flat_map(|source| visible_overlays(source, &visible_binds)).map(|view| (view, true)).collect();
        if plan.marker.is_some() {
            for source in &existing_roots {
                if visible_overlays(source, &visible_binds).is_empty() {
                    automation_overlays.insert((source.clone(), project_view_of(source), plan.binds.len() + 1), true);
                }
            }
        }
        for (view, read_only) in marker_overlays {
            automation_overlays.entry(view).and_modify(|held| *held |= read_only).or_insert(read_only);
        }
        let mut opened_overlays = std::collections::BTreeMap::new();
        if let Some((source, _, opened, _)) = &plan.marker {
            use std::os::unix::ffi::OsStrExt;
            opened_overlays.insert(PathBuf::from(std::ffi::OsStr::from_bytes(source.to_bytes())), opened.try_clone()?);
        }
        for ((source, target, stage), read_only) in automation_overlays {
            if let Some(why) = super::protected::protected_place(&source) { return Err(io::Error::new(io::ErrorKind::PermissionDenied, why)); }
            #[cfg(test)]
            if let Some(swap) = BEFORE_AUTOMATION_OPEN.with(|held| held.borrow_mut().take()) { swap(); }
            use std::os::fd::AsRawFd;
            let opened = match opened_overlays.get(&source) {
                Some(opened) => std::fs::File::try_clone(opened)?,
                None => {
                    let opened = hold_path_entry(&source)?;
                    opened_overlays.insert(source.clone(), opened.try_clone()?);
                    opened
                }
            };
            use std::os::unix::fs::MetadataExt;
            let metadata = opened.metadata()?;
            if metadata.nlink() == 0 && metadata.is_file() {
                return Err(io::Error::other(format!("Git automation {} was unlinked during preparation. The operator must restore this file before retrying, or explicitly approve the intended call.", source.display())));
            }
            if opened.metadata()?.file_type().is_symlink() { return Err(io::Error::other("Git automation changed while its read-only boundary was prepared. The operator must inspect the repository links and retry.")); }
            let held_path = std::fs::read_link(format!("/proc/self/fd/{}", opened.as_raw_fd()))?;
            if held_path != source { return Err(io::Error::other("Git automation changed while its read-only boundary was prepared. The operator must restore stable repository links and retry.")); }
            if let Some(why) = super::protected::protected_place(&held_path) { return Err(io::Error::new(io::ErrorKind::PermissionDenied, why)); }
            if opened.metadata()?.is_dir() { std::fs::create_dir_all(&target)?; }
            else {
                if let Some(parent) = target.parent() { std::fs::create_dir_all(parent)?; }
                prepare_automation_file(&target)?;
            }
            if read_only && expected_inventory_roots.contains(&source) {
                if crate::tools::paths::configured_virtual_environment_at(&source).map_err(|why| io::Error::other(why.cause_and_fix()))? { plan.virtual_environment_read_only = true; }
                else if crate::tools::paths::configured_runtime_prefix_at(&source).map_err(|why| io::Error::other(why.cause_and_fix()))? { plan.runtime_prefix_read_only = true; }
            }
            plan.automation.push((cstring(&source)?, cstring(&target)?, opened));
            plan.automation_stages.push(stage);
            plan.automation_read_only.push(read_only);
        }
        for (source, _, missing, opened, _) in &plan.absent_places {
            // SAFETY: source is a prepared terminated path and opened remains owned by the plan.
            unsafe { check_bound_identity(source.as_ptr(), opened) }.map_err(|why| io::Error::new(why.kind(), "An absent Git configuration parent changed during preparation. The operator must restore its stable directory identity before retrying, or explicitly approve the intended call."))?;
            configuration_child_is_absent(opened, missing).map_err(|why| io::Error::new(why.kind(), "An absent Git configuration place changed during preparation. The operator must review its content and stable parent directory before retrying, or explicitly approve the intended call."))?;
        }
        refresh_temporary_mountpoints(&mut plan)?;
        plan.parallel_binds = sandbox.parallel_profile_bindings(&root)?;
        Ok(ToolTree { plan })
    }

    #[expect(clippy::missing_safety_doc, reason = "The safety contract is in the plain SAFETY note required above this unsafe entry point.")]
    // SAFETY: Runs between `fork` and `exec`, after any namespace the tool joins for
    // its network, and before its limits and filter. Only async-signal-safe
    // calls are made, on strings allocated before the fork.
    pub unsafe fn enter_here(&self) -> io::Result<()> {
        unsafe {
            if libc::unshare(self.plan.clone_flags) != 0 {
                return Err(io::Error::last_os_error());
            }
            if self.plan.clone_flags & libc::CLONE_NEWUSER != 0 {
                let maps = [
                    (SETGROUPS, &b"deny\n"[..]),
                    (UID_MAP, &self.plan.uid_map[..]),
                    (GID_MAP, &self.plan.gid_map[..]),
                ];
                for (file, line) in maps {
                    if !write_file(file.as_ptr() as *const libc::c_char, line) {
                        return Err(io::Error::last_os_error());
                    }
                }
            }
            fork_into_the_namespace(PassOn::Signal)?;
            build_the_tree(&self.plan)?;
            drop_capabilities()?;
            if self.plan.virtual_environment_read_only {
                let notice = crate::tools::paths::CONFIGURED_VENV_NOTICE;
                libc::write(libc::STDERR_FILENO, notice.as_ptr().cast(), notice.len());
            }
            if self.plan.runtime_prefix_read_only {
                let notice = crate::tools::paths::CONFIGURED_RUNTIME_PREFIX_NOTICE;
                libc::write(libc::STDERR_FILENO, notice.as_ptr().cast(), notice.len());
            }
            Ok(())
        }
    }
}

pub(super) unsafe fn drop_capabilities() -> io::Result<()> {
    unsafe { drop_capability_bounds(crate::sandbox::policy::retained_capability_mask()) }
}

unsafe fn drop_capability_bounds(retained: u64) -> io::Result<()> {
    for cap in 0..64u32 {
        if retained & (1u64 << cap) != 0 {
            continue;
        }
        let rc = unsafe { libc::prctl(libc::PR_CAPBSET_DROP, libc::c_ulong::from(cap), 0, 0, 0) };
        if rc != 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINVAL) {
                continue;
            }
            return Err(err);
        }
    }
    Ok(())
}

pub(super) unsafe fn retain_capabilities_for_exec() -> io::Result<()> {
    unsafe { capabilities_for_exec(crate::sandbox::policy::retained_capability_mask(), false) }
}

unsafe fn capabilities_for_exec(retained: u64, keep_setup_privileges: bool) -> io::Result<()> {

    #[repr(C)]
    struct Header { version: u32, pid: i32 }
    #[repr(C)]
    struct Data { effective: u32, permitted: u32, inheritable: u32 }
    let header = Header { version: 0x2008_0522, pid: 0 };
    let mut data = [
        Data { effective: retained as u32, permitted: retained as u32, inheritable: retained as u32 },
        Data { effective: (retained >> 32) as u32, permitted: (retained >> 32) as u32, inheritable: (retained >> 32) as u32 },
    ];
    if keep_setup_privileges {
        if unsafe { libc::syscall(libc::SYS_capget, &header, data.as_mut_ptr()) } != 0 { return Err(io::Error::last_os_error()); }
        data[0].inheritable = retained as u32;
        data[1].inheritable = (retained >> 32) as u32;
    }
    // SAFETY: these kernel ABI structures remain live for the syscall.
    if unsafe { libc::syscall(libc::SYS_capset, &header, data.as_ptr()) } != 0 { return Err(io::Error::last_os_error()); }
    if unsafe { libc::prctl(libc::PR_CAP_AMBIENT, libc::PR_CAP_AMBIENT_CLEAR_ALL, 0, 0, 0) } != 0 { return Err(io::Error::last_os_error()); }
    for cap in 0..64u32 {
        if retained & (1u64 << cap) != 0 && unsafe { libc::prctl(libc::PR_CAP_AMBIENT, libc::PR_CAP_AMBIENT_RAISE, libc::c_ulong::from(cap), 0, 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

impl Sandbox {
    pub fn command(&self, program: &str, args: &[String]) -> io::Result<(Command, PathBuf)> {
        let plan = self.plan()?;
        let newroot = PathBuf::from(String::from_utf8_lossy(plan.newroot.as_bytes()).into_owned());
        self.prepare_tree(&newroot)?;

        let mut command = Command::new(program);
        command.args(args);
        let filter = crate::sandbox::seccomp::filter_for(crate::sandbox::seccomp::Options::standard());
        let local_services = crate::sandbox::seccomp::local_services_confinement_filter();

        // SAFETY: the closure runs between fork and exec and calls only
        // async-signal-safe syscalls. Everything it reads was allocated before
        // the fork and is owned by the closure.
        unsafe {
            command.pre_exec(move || {
                if libc::unshare(plan.clone_flags) != 0 {
                    return Err(io::Error::last_os_error());
                }

                if !write_file(SETGROUPS.as_ptr() as *const libc::c_char, b"deny\n") {
                    return Err(io::Error::last_os_error());
                }
                if !write_file(UID_MAP.as_ptr() as *const libc::c_char, &plan.uid_map) {
                    return Err(io::Error::last_os_error());
                }
                if !write_file(GID_MAP.as_ptr() as *const libc::c_char, &plan.gid_map) {
                    return Err(io::Error::last_os_error());
                }

                fork_into_the_namespace(PassOn::ExitCode)?;
                build_the_tree(&plan)?;

                crate::sandbox::apply_rlimits(&plan.limits)?;
                drop_capability_bounds(0)?;
                capabilities_for_exec(0, true)?;

                filter.install_here()?;
                local_services.install_here()?;
                Ok(())
            });
        }
        Ok((command, newroot))
    }
}

pub fn cleanup(newroot: &Path) {
    let _ = std::fs::remove_dir_all(newroot);
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_file_mount_beneath_tmp_is_not_scheduled_as_a_directory() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("file mount target beneath temporary root", Some(&reason), "this gate after the operator frees scratch space");
            return;
        }
        let base = crate::storage::scratch::root().join(format!("file-mount-plan-{}", crate::session::live::new_id()));
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _fixture = Fixture(base.clone());
        let project = base.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let source = base.join("granted-file");
        std::fs::write(&source, "file grant control").unwrap();
        assert!(source.starts_with("/tmp") && source.is_file(), "the file-grant control was not beneath the temporary root");
        let mut sandbox = super::Sandbox::for_project(project);
        sandbox.extra.push(super::Mount { source:source.clone(), access:super::Access::ReadWrite, approved_roots:Vec::new() });
        let plan = sandbox.plan().unwrap();
        let target = std::path::PathBuf::from(plan.newroot.to_str().unwrap()).join(source.strip_prefix("/").unwrap());
        assert!(plan.binds.iter().any(|(from,to,_,_)| from.to_str().unwrap() == source.to_str().unwrap() && to.to_str().unwrap() == target.to_str().unwrap()), "the real file bind was absent from the plan");
        let tmp = std::path::PathBuf::from(plan.tmp.to_str().unwrap());
        let path = |point: &super::TemporaryMountPoint| tmp.join(point.parent.to_str().unwrap()).join(point.name.to_str().unwrap());
        let normalized = |path: std::path::PathBuf| path.components().collect::<std::path::PathBuf>();
        assert!(plan.tmp_dirs.iter().any(|directory| normalized(path(directory)) == target.parent().unwrap()), "the parent-directory control was not scheduled");
        assert!(!plan.tmp_dirs.iter().any(|directory| normalized(path(directory)) == target), "a regular-file mount target was scheduled for mkdir after the temporary root is mounted");
        assert!(plan.tmp_files.iter().any(|file| normalized(path(file)) == target), "the file target lost its exclusive file placeholder");
    }

    #[test]
    fn a_temporary_inode_alias_has_only_actual_namespace_views() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("temporary inode alias mount views", Some(&reason), "this gate after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _fixture = Fixture(base);
        std::fs::create_dir_all(scratch.join("tmp")).unwrap();
        let alias = scratch.join("tmp/config-alias");
        std::fs::hard_link(project.join(".git/config"), &alias).unwrap();
        let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        let real = root.join("tmp/config-alias");
        let phantom = root.join(alias.strip_prefix("/").unwrap());
        let has = |target: &std::path::Path| tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((source, bound, _), readonly)| source.to_str().unwrap() == alias.to_str().unwrap() && bound.to_str().unwrap() == target.to_str().unwrap() && *readonly);
        let real_seen = has(&real);
        let phantom_seen = has(&phantom);
        drop(tree); super::cleanup(&root);
        assert!(real_seen, "the real temporary inode alias lost its readonly overlay");
        assert!(!phantom_seen, "an invisible host spelling acquired a bind target beneath the replaced temporary root");
    }

    #[test]
    fn metadata_path_openers_follow_links_only_when_requested() {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::MetadataExt;
        let named = std::path::Path::new("/proc/self/exe");
        let entry = super::hold_path_entry(named).unwrap();
        let held = entry.metadata().unwrap();
        let original = std::fs::symlink_metadata(named).unwrap();
        assert!(held.file_type().is_symlink());
        assert_eq!((held.dev(), held.ino()), (original.dev(), original.ino()));
        let followed = super::hold_path_following(named).unwrap();
        assert!(followed.metadata().unwrap().is_file());
        for opened in [&entry, &followed] {
            // SAFETY: the owned descriptor remains open throughout F_GETFD, which takes no pointer.
            assert_eq!(unsafe { libc::fcntl(opened.as_raw_fd(), libc::F_GETFD) } & libc::FD_CLOEXEC, libc::FD_CLOEXEC);
        }
    }

    #[test]
    fn temporary_mountpoint_creation_preserves_files_and_refuses_links() {
        use std::os::unix::fs::MetadataExt;
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("temporary mountpoint creation", Some(&reason), "this gate after the operator frees scratch space");
            return;
        }
        let base = crate::storage::scratch::root().join(format!("temporary-mountpoints-{}", crate::session::live::new_id()));
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _fixture = Fixture(base.clone());
        let project = base.join("project"); let tmp = base.join("tmp"); let outside = base.join("outside");
        for directory in [&project, &tmp, &outside] { std::fs::create_dir_all(directory).unwrap(); }
        let mut plan = super::Sandbox::for_project(project).plan().unwrap();
        plan.tmp = super::cstring(&tmp).unwrap();
        let file = tmp.join("folder/target");
        (plan.tmp_dirs, plan.tmp_files) = super::temporary_mountpoints(&tmp, [(file.clone(), false)]).unwrap();
        // SAFETY: the plan contains only names beneath this test's private temporary directory.
        unsafe { super::prepare_temporary_mountpoints(&plan) }.unwrap();
        assert!(file.is_file() && file.parent().unwrap().is_dir());
        std::fs::write(&file, "preserved").unwrap();
        let original = std::fs::metadata(&file).unwrap();
        // SAFETY: the same private fixture is held by this test.
        unsafe { super::prepare_temporary_mountpoints(&plan) }.unwrap();
        let current = std::fs::metadata(&file).unwrap();
        assert_eq!((original.dev(), original.ino()), (current.dev(), current.ino()));
        assert_eq!(std::fs::read(&file).unwrap(), b"preserved");
        let alias = tmp.join("folder/alias"); std::fs::hard_link(&file, &alias).unwrap();
        (plan.tmp_dirs, plan.tmp_files) = super::temporary_mountpoints(&tmp, [(alias.clone(), false)]).unwrap();
        // SAFETY: the existing hardlink remains inside this fixture.
        unsafe { super::prepare_temporary_mountpoints(&plan) }.unwrap();
        assert_eq!(std::fs::metadata(&alias).unwrap().ino(), original.ino());
        std::os::unix::fs::symlink(&outside, tmp.join("redirect")).unwrap();
        (plan.tmp_dirs, plan.tmp_files) = super::temporary_mountpoints(&tmp, [(tmp.join("redirect/new"), false)]).unwrap();
        // SAFETY: refusal is measured through the prepared no-follow temporary-root boundary.
        assert!(unsafe { super::prepare_temporary_mountpoints(&plan) }.is_err());
        assert!(!outside.join("new").exists());
        let untouched = outside.join("untouched"); std::fs::write(&untouched, "outside control").unwrap();
        let leaf = tmp.join("folder/link"); std::os::unix::fs::symlink(&untouched, &leaf).unwrap();
        (plan.tmp_dirs, plan.tmp_files) = super::temporary_mountpoints(&tmp, [(leaf, false)]).unwrap();
        // SAFETY: the terminal symlink is a controlled fixture input and must be refused.
        assert!(unsafe { super::prepare_temporary_mountpoints(&plan) }.is_err());
        assert_eq!(std::fs::read(untouched).unwrap(), b"outside control");
        assert!(super::temporary_mountpoints(&tmp, [(file.clone(), false), (file, true)]).is_err());
    }

    #[test]
    fn an_external_marker_target_survives_temporary_root_replacement() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("external marker mountpoint", Some(&reason), "this gate after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _fixture = Fixture(base.clone());
        let metadata = base.join("external-metadata");
        std::fs::rename(project.join(".git"), &metadata).unwrap();
        std::os::unix::fs::symlink(&metadata, project.join(".git")).unwrap();
        assert!(marker_host_git(&project, &["status", "--porcelain"]).status.success(), "the external marker Git control did not work");
        let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        let marker = tree.plan.marker.as_ref().unwrap();
        let target = std::path::PathBuf::from(marker.1.to_str().unwrap());
        let tmp = std::path::PathBuf::from(tree.plan.tmp.to_str().unwrap());
        let prepared = tree.plan.tmp_dirs.iter().any(|point| tmp.join(point.parent.to_str().unwrap()).join(point.name.to_str().unwrap()).components().collect::<std::path::PathBuf>() == target);
        let readonly = marker.3;
        drop(tree); super::cleanup(&root);
        assert!(readonly, "the external metadata capability became writable without a grant");
        assert!(prepared, "the external marker mountpoint would disappear when the temporary root is bound");
    }

    #[test]
    fn automation_placeholders_reuse_regular_files_without_following_links() {
        let measured = std::time::Instant::now();
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < 10_500_000_000 {
            crate::enforcement::stood_down("automation mount placeholder", Some("scratch has less than 10.5 GB free"), "this row after the operator frees scratch space");
            return;
        }
        let root = crate::storage::scratch::root().join(format!("automation-placeholder-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("target");
        let fresh = super::prepare_automation_file(&target);
        std::fs::write(&target, b"preserved").unwrap();
        let existing = super::prepare_automation_file(&target);
        let contents = std::fs::read(&target).unwrap();
        let linked = root.join("linked");
        std::os::unix::fs::symlink(&target, &linked).unwrap();
        let refused = super::prepare_automation_file(&linked);
        let after_link = std::fs::read(&target).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(fresh.is_ok() && existing.is_ok(), "regular placeholder control failed: {fresh:?} {existing:?}");
        assert_eq!(contents, b"preserved");
        assert!(refused.is_err(), "a linked automation placeholder was accepted");
        assert_eq!(after_link, b"preserved");
        eprintln!("measured atomic creation, existing-byte preservation and linked-placeholder refusal in {:?}", measured.elapsed());
    }

    #[test]
    fn namespace_mount_stages_cover_automation_and_evidence() {
        use std::os::unix::process::CommandExt;
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < 10_500_000_000 {
            crate::enforcement::stood_down("namespace mount stages", Some("scratch has less than 10.5 GB free"), "this row after the operator frees scratch space");
            return;
        }
        if !super::Sandbox::available() {
            crate::enforcement::stood_down("namespace mount stages", super::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let base = crate::storage::scratch::root().join(format!("mount-stages-{}", crate::session::live::new_id()));
        let project = base.join("project");
        let scratch = base.join("scratch");
        std::fs::create_dir_all(project.join(".git/hooks")).unwrap();
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::write(project.join(".git/config"), "[core]\n").unwrap();
        for (evidence, protect) in [(false, false), (false, true), (true, true)] {
            let diagnostics = base.join("diagnostics");
            let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, evidence, protect).unwrap();
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", "printf control"]);
            command.stderr(std::fs::File::create(&diagnostics).unwrap());
            // SAFETY: the owned tree enters through prepared syscall-only setup before exec.
            unsafe { command.pre_exec(move || tree.enter_here()); }
            let result = command.output();
            let stages = std::fs::read_to_string(&diagnostics).unwrap();
            eprintln!("evidence={evidence} protect={protect} stages={stages} result={result:?}");
            assert!(result.as_ref().is_ok_and(|out| out.status.success() && out.stdout == b"control"), "namespace mount road failed: {stages} {result:?}");
        }
        let diagnostics = base.join("diagnostics");
        let mut refused = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        assert!(!refused.plan.automation.is_empty());
        refused.plan.automation[0].1 = super::cstring(&base.join("absent-target")).unwrap();
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", "printf escaped"]);
        command.stderr(std::fs::File::create(&diagnostics).unwrap());
        // SAFETY: the owned tree performs only prepared syscalls and must fail before exec.
        unsafe { command.pre_exec(move || refused.enter_here()); }
        let result = command.output();
        let stages = std::fs::read_to_string(&diagnostics).unwrap();
        assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::ENOENT), "the failed mount lost its kernel errno: {stages}");
        assert!(stages.contains("namespace automation bind failed"), "the failing mount was not attributed: {stages}");
        eprintln!("measured refused automation mount with original errno and stage: {stages}");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn mount_stage_errors_never_allow_the_launch_to_continue() {
        let start = std::time::Instant::now();
        for errno in [libc::EINVAL, libc::EPERM, libc::EIO] {
            let result = super::mount_stage(Err(std::io::Error::from_raw_os_error(errno)), b"namespace mount error control\n")
                .and_then(|()| std::process::Command::new("/bin/sh").args(["-c", "exit 0"]).status());
            assert_eq!(result.unwrap_err().raw_os_error(), Some(errno));
        }
        assert!(super::mount_stage(Ok(()), b"namespace mount success control\n").and_then(|()| std::process::Command::new("/bin/sh").args(["-c", "exit 0"]).status()).unwrap().success());
        eprintln!("measured mount-stage error propagation and executable control in {:?}", start.elapsed());
    }


    #[test]
    fn namespace_automation_replacements_refuse_before_exec() {
        use std::os::unix::process::CommandExt;
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < 10_500_000_000 {
            crate::enforcement::stood_down("namespace automation identity", Some("scratch has less than 10.5 GB free"), "this row after the operator frees scratch space");
            return;
        }
        if !super::Sandbox::available() {
            crate::enforcement::stood_down("namespace automation identity", super::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let base = crate::storage::scratch::root().join(format!("automation-identity-{}", crate::session::live::new_id()));
        let project = base.join("project");
        let scratch = base.join("scratch");
        std::fs::create_dir_all(project.join(".git/hooks")).unwrap();
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::write(project.join(".git/config"), "[core]\n").unwrap();
        for (name, directory) in [("config", false), ("hooks", true)] {
            let diagnostics = base.join("diagnostics");
            let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
            let source = project.join(".git").join(name);
            let retained = base.join("retained");
            std::fs::rename(&source, &retained).unwrap();
            if directory { std::fs::create_dir(&source).unwrap(); }
            else { std::fs::write(&source, "replacement").unwrap(); }
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", "printf escaped"]);
            command.stderr(std::fs::File::create(&diagnostics).unwrap());
            // SAFETY: prepared namespace syscalls must reject the changed source before exec.
            unsafe { command.pre_exec(move || tree.enter_here()); }
            let result = command.output();
            let stages = std::fs::read_to_string(&diagnostics).unwrap();
            if directory { std::fs::remove_dir(&source).unwrap(); }
            else { std::fs::remove_file(&source).unwrap(); }
            std::fs::rename(&retained, &source).unwrap();
            assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::EXDEV), "changed {name} lost its identity refusal: {stages}");
            assert!(stages.contains("namespace automation identity changed"), "changed {name} failed at another stage: {stages}");
            eprintln!("measured post-preparation {name} replacement refused before exec: {stages}");
        }
        std::fs::remove_dir_all(base).unwrap();
    }
    struct ForeignRepositoryFixture {
        base: std::path::PathBuf,
        project: std::path::PathBuf,
        nested: std::path::PathBuf,
        scratch: std::path::PathBuf,
    }

    impl Drop for ForeignRepositoryFixture {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.base); }
    }

    fn foreign_repository_fixture() -> Option<ForeignRepositoryFixture> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("foreign repository writable grant", Some(&reason), "this row after the operator frees scratch space");
            return None;
        }
        let (base, project, scratch) = marker_fixture();
        let nested = project.join("sub");
        std::fs::create_dir(&nested).unwrap();
        std::fs::create_dir_all(project.join("tools/hooks")).unwrap();
        std::fs::write(project.join("tools/hooks/pre-commit"), "original").unwrap();
        std::fs::write(project.join(".lfsconfig"), "[lfs]\n").unwrap();
        assert!(marker_host_git(&project, &["config", "core.hooksPath", "tools/hooks"]).status.success());
        let marker = project.join(".git");
        std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o777)).unwrap();
        // SAFETY: geteuid takes no arguments and returns the effective user id.
        let operator = unsafe { libc::geteuid() };
        let foreign = if operator == 65534 { 65533 } else { 65534 };
        let fixture = ForeignRepositoryFixture { base, project, nested, scratch };
        let mut command = if operator == 0 { std::process::Command::new("/usr/bin/python3") } else {
            let mut command = std::process::Command::new("/usr/bin/sudo");
            command.args(["-n", "/usr/bin/python3"]);
            command
        };
        let output = command.args(["-c", "import os,sys;os.chown(sys.argv[1],int(sys.argv[2]),-1,follow_symlinks=False)"]).arg(&marker).arg(foreign.to_string()).output();
        if !output.as_ref().is_ok_and(|output| output.status.success()) {
            crate::enforcement::stood_down("foreign repository writable grant", Some("the fixture requires root or passwordless ownership changes for its own marker"), "crates/resolute/ops/verify-sandbox-in-container.sh as root");
            return None;
        }
        assert_eq!(std::fs::symlink_metadata(&marker).unwrap().uid(), foreign);
        std::fs::write(marker.join("hooks/pre-commit"), "writable-control").unwrap();
        eprintln!("observed a real foreign marker with mode 0777 and a writable hook control");
        Some(fixture)
    }

    #[test]
    fn declared_writable_foreign_repository_keeps_automation_protected() {
        let Some(fixture) = foreign_repository_fixture() else { return; };
        let mut failures = Vec::new();
        for (source, access, present) in [
            (None, super::Access::ReadOnly, false),
            (Some(fixture.project.clone()), super::Access::ReadOnly, false),
            (Some(fixture.project.clone()), super::Access::ReadWrite, true),
            (Some(fixture.project.join(".git")), super::Access::ReadWrite, true),
            (Some(fixture.base.clone()), super::Access::ReadWrite, true),
        ] {
            let declared: Vec<_> = source.into_iter().map(|source| super::Mount { approved_roots: Vec::new(), source, access }).collect();
            let tree = super::ToolTree::prepared_for_with_access(&fixture.nested, &fixture.scratch, true, &declared, None, false, true).unwrap();
            let marker = tree.plan.marker.as_ref().map(|(_, _, _, read_only)| *read_only);
            let automation: Vec<_> = tree.plan.automation.iter().map(|(source, _, _)| std::path::PathBuf::from(source.to_str().unwrap())).collect();
            if present {
                if marker != Some(false) { failures.push(format!("a declared foreign repository lost its writable marker: {declared:?}: {marker:?}")); }
                for source in [fixture.project.join(".git/config"), fixture.project.join(".git/hooks"), fixture.project.join("tools/hooks"), fixture.project.join(".lfsconfig")] {
                    if !automation.contains(&source) { failures.push(format!("a declared foreign repository lost automation {}: {declared:?}", source.display())); }
                }
            } else {
                assert!(marker.is_none() && automation.is_empty(), "a foreign ancestor outside writable grants supplied a boundary");
                eprintln!("observed the no-grant and read-only foreign ancestor exclusion control");
            }
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            drop(tree);
            super::cleanup(&root);
        }
        if !crate::tools::paths::git_automation_place(&fixture.project.join("tools/hooks/pre-commit"), &fixture.nested) {
            failures.push("classifier discovery lost the foreign repository's configured hooks".to_string());
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn foreign_repository_existing_external_hook_grants_stay_clipped_and_readonly() {
        let Some(fixture) = foreign_repository_fixture() else { return; };
        let outer = fixture.base.join("external-tools");
        let hooks = outer.join("hooks");
        let hook = hooks.join("pre-commit");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(&hook, "existing hook control").unwrap();
        assert!(marker_host_git(&fixture.project, &["config", "--file", fixture.project.join(".git/config").to_str().unwrap(), "core.hooksPath", hooks.to_str().unwrap()]).status.success());
        let started = std::time::Instant::now();
        let mut failures = Vec::new();
        for grant in [None, Some(outer), Some(hooks.clone()), Some(hook.clone())] {
            let declared: Vec<_> = grant.iter().map(|source| super::Mount { approved_roots: Vec::new(), source: source.clone(), access: super::Access::ReadWrite }).collect();
            let approved = super::ToolTree::prepared_for_with_access(&fixture.nested, &fixture.scratch, true, &declared, None, false, false).unwrap();
            assert!(approved.plan.marker.is_none() && approved.plan.automation.is_empty());
            let root = std::path::PathBuf::from(approved.plan.newroot.to_str().unwrap());
            drop(approved); super::cleanup(&root);
            let tree = super::ToolTree::prepared_for_with_access(&fixture.nested, &fixture.scratch, true, &declared, None, false, true).unwrap();
            assert!(tree.plan.marker.is_none(), "external hook grant authorized a foreign marker");
            if let Some(grant) = grant {
                let expected = if grant.starts_with(&hooks) { &grant } else { &hooks };
                let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
                let target = root.join(expected.strip_prefix("/").unwrap());
                let stage = tree.plan.binds.iter().position(|(source, _, readonly, _)| source.to_str().unwrap() == grant.to_str().unwrap() && !readonly).expect("writable external grant control disappeared") + 1;
                if !tree.plan.automation.iter().enumerate().any(|(index, (source, bound, _))| source.to_str().unwrap() == expected.to_str().unwrap() && bound.to_str().unwrap() == target.to_str().unwrap() && tree.plan.automation_read_only[index] && tree.plan.automation_stages[index] == stage) { failures.push(format!("external hook grant lost readonly overlay: {}", grant.display())); }
                if tree.plan.automation.iter().any(|(source, _, _)| {
                    let source = std::path::Path::new(source.to_str().unwrap());
                    !source.starts_with(&fixture.nested) && !source.starts_with(&grant)
                }) { failures.push(format!("external hook grant exposed a broader parent or foreign metadata: {}", grant.display())); }
            } else { assert!(tree.plan.automation.is_empty(), "ungranted external hooks became visible"); }
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            drop(tree); super::cleanup(&root);
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        eprintln!("measured external foreign hooks ancestor, folder, file and no-grant controls in {:?}", started.elapsed());
    }

    #[test]
    fn foreign_repository_inner_grants_keep_automation_readonly() {
        let Some(fixture) = foreign_repository_fixture() else { return; };
        let started = std::time::Instant::now();
        let mut failures = Vec::new();
        for (grant, protected) in [
            (".git/config", ".git/config"),
            (".git/hooks", ".git/hooks"),
            (".git/hooks/pre-commit", ".git/hooks"),
            ("tools", "tools/hooks"),
            ("tools/hooks", "tools/hooks"),
            ("tools/hooks/pre-commit", "tools/hooks"),
        ] {
            let source = fixture.project.join(grant);
            let protected = fixture.project.join(protected);
            let declared = [super::Mount { approved_roots: Vec::new(), source: source.clone(), access: super::Access::ReadWrite }];
            let unprotected = super::ToolTree::prepared_for_with_access(&fixture.nested, &fixture.scratch, true, &declared, None, false, false).unwrap();
            assert!(unprotected.plan.marker.is_none() && unprotected.plan.automation.is_empty(), "approved grant control unexpectedly protects {grant}");
            let root = std::path::PathBuf::from(unprotected.plan.newroot.to_str().unwrap());
            drop(unprotected); super::cleanup(&root);
            let tree = super::ToolTree::prepared_for_with_access(&fixture.nested, &fixture.scratch, true, &declared, None, false, true).unwrap();
            assert!(tree.plan.marker.is_none(), "an inner grant incorrectly authorizes the foreign marker: {grant}");
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            let projected = if source.starts_with(&protected) { &source } else { &protected };
            let target = root.join(projected.strip_prefix("/").unwrap());
            let stage = tree.plan.binds.iter().position(|(held, _, read_only, _)| held.to_str().unwrap() == source.to_str().unwrap() && !read_only).expect("writable grant positive control disappeared") + 1;
            let covered = tree.plan.automation.iter().enumerate().any(|(index, (held, view, _))| {
                held.to_str().unwrap() == projected.to_str().unwrap() && view.to_str().unwrap() == target.to_str().unwrap()
                    && tree.plan.automation_read_only[index] && tree.plan.automation_stages[index] == stage
            });
            if !covered { failures.push(format!("foreign repository inner grant lost readonly automation: {grant}")); }
            let widened = tree.plan.automation.iter().any(|(held, _, _)| {
                let held = std::path::Path::new(held.to_str().unwrap());
                held.starts_with(&fixture.project) && !held.starts_with(&fixture.nested) && !held.starts_with(&source)
            });
            if widened { failures.push(format!("foreign repository grant exposed automation beyond its source: {grant}")); }
            drop(tree); super::cleanup(&root);
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        eprintln!("measured six foreign repository inner grant shapes and approved/writable controls in {:?}", started.elapsed());
    }

    #[test]
    fn namespace_declared_foreign_repository_hooks_remain_readonly() {
        if !git_marker_runtime_available() { return; }
        let Some(fixture) = foreign_repository_fixture() else { return; };
        let declared = [super::Mount { approved_roots: Vec::new(), source: fixture.project.clone(), access: super::Access::ReadWrite }];
        let output = marker_tree_run(&fixture.nested, &fixture.scratch, true, &declared, "set -e; printf ordinary > ordinary; if printf changed > ../.git/hooks/pre-commit; then exit 61; fi; if printf changed > ../.git/config; then exit 62; fi; if printf changed > ../tools/hooks/pre-commit; then exit 63; fi; if printf changed > ../.lfsconfig; then exit 64; fi; printf measured");
        assert!(output.status.success(), "foreign writable repository automation escaped protection: {}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert_eq!(output.stdout, b"measured");
        assert_eq!(std::fs::read(fixture.project.join(".git/hooks/pre-commit")).unwrap(), b"writable-control");
        assert_eq!(std::fs::read(fixture.project.join("tools/hooks/pre-commit")).unwrap(), b"original");
        assert_eq!(std::fs::read(fixture.nested.join("ordinary")).unwrap(), b"ordinary");
        eprintln!("measured foreign writable repository hook and configuration denial with ordinary writes retained");
    }

    #[test]
    fn foreign_ancestor_markers_do_not_supply_or_refuse_a_boundary() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("foreign ancestor marker ownership", Some(&reason), "this row after the operator frees scratch space");
            return;
        }
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        // SAFETY: geteuid has no arguments and returns the current effective user id.
        let operator = unsafe { libc::geteuid() };
        let foreign = if operator == 65534 { 65533 } else { 65534 };
        let mut failures = Vec::new();
        for kind in ["directory", "symlink", "fifo", "hardlink"] {
            let (base, outer, scratch) = marker_fixture();
            let _fixture = Fixture(base);
            let shared = outer.join("shared");
            let project = shared.join("project");
            std::fs::create_dir_all(&project).unwrap();
            let metadata = shared.join("metadata");
            std::fs::create_dir(&metadata).unwrap();
            assert!(marker_host_git(&metadata, &["init", "-q"]).status.success());
            let marker = shared.join(".git");
            match kind {
                "directory" => {
                    std::fs::rename(metadata.join(".git"), &marker).unwrap();
                    std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o777)).unwrap();
                    assert_eq!(crate::tools::paths::git_marker(&project).unwrap(), Some(marker.clone()), "owned enclosing marker control disappeared");
                }
                "symlink" => std::os::unix::fs::symlink(metadata.join(".git"), &marker).unwrap(),
                "fifo" => { assert!(std::process::Command::new("mkfifo").arg(&marker).status().unwrap().success()); }
                _ => {
                    std::fs::write(&marker, "gitdir: metadata/.git\n").unwrap();
                    std::fs::hard_link(&marker, shared.join("marker-alias")).unwrap();
                }
            }
            let mut chown = if operator == 0 { std::process::Command::new("/usr/bin/python3") } else {
                let mut command = std::process::Command::new("/usr/bin/sudo");
                command.args(["-n", "/usr/bin/python3"]); command
            };
            let changed = chown.args(["-c", "import os,sys;os.chown(sys.argv[1],int(sys.argv[2]),-1,follow_symlinks=False)"]).arg(&marker).arg(foreign.to_string()).output();
            if !changed.as_ref().is_ok_and(|output| output.status.success()) {
                crate::enforcement::stood_down("foreign ancestor marker ownership", Some("the fixture needs root or passwordless chown for its own marker"), "crates/resolute/ops/verify-sandbox-in-container.sh as root");
                return;
            }
            assert_eq!(std::fs::symlink_metadata(&marker).unwrap().uid(), foreign);
            if kind == "directory" { assert!(crate::tools::paths::the_enclosing_repository(&project).is_empty(), "existing foreign repository ownership control disappeared"); }
            match crate::tools::paths::git_marker(&project) {
                Ok(None) => (),
                other => failures.push(format!("foreign {kind} marker selected or refused: {other:?}")),
            }
            match super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true) {
                Ok(tree) => {
                    if tree.plan.marker.is_some() || !tree.plan.automation.is_empty() { failures.push(format!("foreign {kind} marker supplied a mount")); }
                    let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
                    drop(tree); super::cleanup(&root);
                }
                Err(error) => failures.push(format!("foreign {kind} marker refused protected preparation: {error}")),
            }
            if kind == "directory" {
                if crate::tools::paths::git_marker(&shared).unwrap() != Some(marker.clone()) { failures.push("an explicit project marker was discarded by the ancestor ownership policy".to_string()); }
                let tree = super::ToolTree::prepared_for_with_access(&shared, &scratch, true, &[], None, false, true).expect("an explicitly selected project must retain its existing Git protection");
                if tree.plan.marker.is_none() || tree.plan.automation.is_empty() { failures.push("an explicit project marker lost its marker or configuration protection".to_string()); }
                let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap()); drop(tree); super::cleanup(&root);
                eprintln!("measured explicit project authority for the same foreign-owned directory marker");
            }
            eprintln!("measured actual foreign uid {foreign} for ancestor marker {kind}, with owned outer repository and ownership controls");
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn declared_writable_repository_markers_keep_nested_metadata_writable() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("nested writable marker preparation", Some(&reason), "this row after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let nested = project.join("sub");
        std::fs::create_dir(&nested).unwrap();
        let mut failures = Vec::new();
        for (source, access, evidence, expected_read_only) in [
            (None, super::Access::ReadOnly, false, true),
            (Some(project.clone()), super::Access::ReadWrite, false, false),
            (Some(project.join(".git")), super::Access::ReadWrite, false, false),
            (Some(project.clone()), super::Access::ReadOnly, false, true),
            (Some(project.clone()), super::Access::ReadWrite, true, true),
        ] {
            let declared: Vec<_> = source.into_iter().map(|source| super::Mount { approved_roots:Vec::new(), source, access }).collect();
            let tree = super::ToolTree::prepared_for_with_access(&nested, &scratch, true, &declared, None, evidence, true).unwrap();
            let observed = tree.plan.marker.as_ref().map(|(_, _, _, read_only)| *read_only);
            if observed != Some(expected_read_only) { failures.push(format!("declared={declared:?}, evidence={evidence}, marker read_only={observed:?}, expected={expected_read_only}")); }
            assert!(!tree.plan.automation.is_empty(), "existing configuration protection disappeared under the writable grant");
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            drop(tree); super::cleanup(&root);
        }
        std::fs::remove_dir_all(base).unwrap();
        eprintln!("measured nested marker plans for repository and metadata writable grants, no-grant, read-only and evidence controls");
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn automation_regular_file_aliases_keep_compatible_protected_preparation() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("automation file aliases", Some(&reason), "this row after the operator frees scratch space");
            return;
        }
        let mut failures = Vec::new();
        for name in [".git/config", ".lfsconfig", ".pre-commit-config.yaml"] {
            let (base, project, scratch) = marker_fixture();
            let source = project.join(name);
            if name != ".git/config" { std::fs::write(&source, "ordinary").unwrap(); }
            let prepare = |protected| {
                let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, protected)?;
                let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
                drop(tree); super::cleanup(&root);
                Ok::<(), std::io::Error>(())
            };
            prepare(true).expect("single-link automation control must prepare");
            std::fs::hard_link(&source, project.join("alias")).unwrap();
            prepare(false).expect("approved automation alias control must prepare");
            if let Err(error) = prepare(true) { failures.push(format!("compatible hardlinked automation refused: {name}: {error}")); }
            std::fs::remove_dir_all(base).unwrap();
            eprintln!("measured single-link and approved controls for automation alias {name}");
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn marker_refusals_name_the_marker_and_repair_owner() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("marker refusal paths", Some(&reason), "this row after the operator frees scratch space");
            return;
        }
        let mut failures = Vec::new();
        for kind in ["hardlink", "fifo"] {
            let (base, project, scratch) = marker_fixture();
            std::fs::rename(project.join(".git"), project.join("metadata")).unwrap();
            let marker = project.join(".git");
            if kind == "hardlink" {
                std::fs::write(&marker, "gitdir: metadata\n").unwrap();
                std::fs::hard_link(&marker, project.join("alias")).unwrap();
            } else { assert!(std::process::Command::new("mkfifo").arg(&marker).status().unwrap().success()); }
            let approved = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, false).unwrap();
            let root = std::path::PathBuf::from(approved.plan.newroot.to_str().unwrap()); drop(approved); super::cleanup(&root);
            if kind == "hardlink" {
                let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).expect("hardlinked marker must retain protected preparation");
                assert!(tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((source, _, _), readonly)| source.to_str().unwrap() == project.join("alias").to_str().unwrap() && *readonly));
                let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap()); drop(tree); super::cleanup(&root);
            } else {
                let refused = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).err().expect("unsafe marker control must refuse");
                let message = refused.to_string();
                if !message.contains(&marker.display().to_string()) || !message.contains("operator") { failures.push(format!("marker refusal omitted its path or repair owner: {message}")); }
            }
            std::fs::remove_dir_all(base).unwrap();
            eprintln!("measured approved and refusal controls for marker {kind}");
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn nested_project_writable_alias_keeps_marker_replacement_boundary() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("nested project writable marker alias", Some(&reason), "crates/resolute/ops/verify-sandbox-in-container.sh after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let nested = project.join("sub");
        std::fs::create_dir_all(&nested).unwrap();
        let alias = base.join("lent");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        let declared = [super::Mount { source: alias.clone(), access: super::Access::ReadWrite, approved_roots: Vec::new() }];
        let tree = super::ToolTree::prepared_for_with_access(&nested, &scratch, true, &declared, None, false, true).unwrap();
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        let marker = project.join(".git");
        let visible = root.join(alias.strip_prefix("/").unwrap()).join(".git");
        assert!(tree.plan.binds.iter().any(|(source, target, readonly, _)| source.to_str().unwrap() == project.to_str().unwrap() && target.to_str().unwrap() == root.join(alias.strip_prefix("/").unwrap()).to_str().unwrap() && !readonly));
        let primary = tree.plan.marker.as_ref().unwrap();
        assert!(!primary.3);
        assert_eq!(primary.1.to_str().unwrap(), root.join(marker.strip_prefix("/").unwrap()).to_str().unwrap());
        assert_ne!(primary.1.to_str().unwrap(), visible.to_str().unwrap());
        let covered = tree.plan.automation.iter().any(|(source, target, held)| source.to_str().unwrap() == marker.to_str().unwrap() && target.to_str().unwrap() == visible.to_str().unwrap() && held.metadata().unwrap().is_dir());
        drop(tree);
        super::cleanup(&root);
        std::fs::remove_dir_all(base).unwrap();
        eprintln!("measured writable ancestor alias grant and distinct writable primary marker controls");
        assert!(covered, "writable ancestor alias lacks its marker replacement boundary");
    }

    #[test]
    fn namespace_nested_project_writable_alias_denies_marker_replacement() {
        if !git_marker_runtime_available() { return; }
        for protected in [false, true] {
            let (base, project, scratch) = marker_fixture();
            let nested = project.join("sub");
            std::fs::create_dir_all(&nested).unwrap();
            let alias = base.join("lent");
            std::os::unix::fs::symlink(&project, &alias).unwrap();
            let original = std::fs::read(project.join(".git/config")).unwrap();
            let declared = [super::Mount { source: alias.clone(), access: super::Access::ReadWrite, approved_roots: Vec::new() }];
            let marker = crate::cli::shell_quote(alias.join(".git").to_str().unwrap());
            let retained = crate::cli::shell_quote(alias.join("retained").to_str().unwrap());
            let work_tree = crate::cli::shell_quote(alias.to_str().unwrap());
            let payload = format!("set -e; printf ordinary > tracked; git --git-dir={marker} --work-tree={work_tree} -C {work_tree} add sub/tracked; printf object-control | git --git-dir={marker} hash-object -w --stdin >/dev/null; if printf changed > {marker}/config; then printf config-written; else printf config-denied; fi; if mv {marker} {retained}; then mkdir {marker}; printf '[core]\n' > {marker}/config; printf changed; else printf denied; fi");
            let output = marker_tree_run(&nested, &scratch, protected, &declared, &payload);
            let ordinary = std::fs::read(nested.join("tracked")).ok();
            let data_root = if protected { project.join(".git") } else { project.join("retained") };
            let index = std::fs::read(data_root.join("index")).ok();
            let after = std::fs::read(project.join(".git/config")).ok();
            let expected = if protected { b"config-denieddenied".as_slice() } else { b"config-writtenchanged".as_slice() };
            std::fs::remove_dir_all(base).unwrap();
            assert!(output.status.success(), "nested marker alias launch failed: {}", String::from_utf8_lossy(&output.stderr));
            assert_eq!(output.stdout, expected);
            assert_eq!(ordinary.as_deref(), Some(b"ordinary".as_slice()));
            assert!(index.as_ref().is_some_and(|bytes| bytes.starts_with(b"DIRC")), "the real Git index write control did not complete");
            assert_eq!(after.as_deref() == Some(original.as_slice()), protected);
            eprintln!("measured nested writable marker alias protected={protected}: ordinary, index and object writes; marker replacement control");
        }
    }

    #[test]
    fn linked_project_metadata_grants_keep_every_visible_configuration_readonly() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("linked project metadata grant views", Some(&reason), "crates/resolute/ops/verify-sandbox-in-container.sh after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let alias = base.join("linked-view");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        let mut failures = Vec::new();
        for granted in [project.join(".git"), project.join(".git/config")] {
            let declared = [super::Mount { source: granted.clone(), access: super::Access::ReadWrite, approved_roots: Vec::new() }];
            let tree = super::ToolTree::prepared_for_with_access(&alias, &scratch, true, &declared, None, false, true).unwrap();
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            let canonical = root.join(project.strip_prefix("/").unwrap()).join(".git/config");
            let spelled = root.join(alias.strip_prefix("/").unwrap()).join(".git/config");
            assert!(tree.plan.binds.iter().any(|(source, _, readonly, _)| source.to_str().unwrap() == granted.to_str().unwrap() && !readonly), "the explicit metadata grant control was not present");
            eprintln!("observed explicit writable canonical metadata grant control: {}", granted.display());
            for target in [canonical, spelled] {
                if !tree.plan.automation.iter().any(|(source, bound, _)| source.to_str().unwrap() == project.join(".git/config").to_str().unwrap() && bound.to_str().unwrap() == target.to_str().unwrap()) { failures.push(format!("visible Git configuration grant view lacks readonly overlay: {}", target.display())); }
            }
            drop(tree); super::cleanup(&root);
        }
        std::fs::remove_dir_all(base).unwrap();
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn linked_project_descendant_grants_keep_directory_protection() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("linked project descendant grant views", Some(&reason), "crates/resolute/ops/verify-sandbox-in-container.sh after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let alias = base.join("linked-view");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        let protected = project.join(".git/hooks");
        let granted = protected.join("nested");
        std::fs::create_dir_all(&granted).unwrap();
        std::fs::write(granted.join("control"), b"control").unwrap();
        let declared = [super::Mount { source: granted.clone(), access: super::Access::ReadWrite, approved_roots: Vec::new() }];
        let tree = super::ToolTree::prepared_for_with_access(&alias, &scratch, true, &declared, None, false, true).unwrap();
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        assert!(tree.plan.binds.iter().any(|(source, _, readonly, _)| source.to_str().unwrap() == granted.to_str().unwrap() && !readonly), "the descendant writable grant control was absent");
        assert_eq!(std::fs::read(granted.join("control")).unwrap(), b"control");
        let target = root.join(granted.strip_prefix("/").unwrap());
        let covered = tree.plan.automation.iter().any(|(source, bound, held)| {
            source.to_str().unwrap() == granted.to_str().unwrap()
                && bound.to_str().unwrap() == target.to_str().unwrap()
                && held.metadata().unwrap().is_dir()
        });
        drop(tree);
        super::cleanup(&root);
        std::fs::remove_dir_all(base).unwrap();
        assert!(covered, "a separately granted descendant of protected hooks lost its readonly overlay");
        eprintln!("measured writable descendant bind and held readonly overlay");
    }

    #[test]
    fn linked_project_marker_file_grants_keep_every_view_readonly() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("linked project marker grant views", Some(&reason), "crates/resolute/ops/verify-sandbox-in-container.sh after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        std::fs::rename(project.join(".git"), project.join("metadata")).unwrap();
        std::fs::write(project.join(".git"), "gitdir: metadata\n").unwrap();
        let alias = base.join("linked-view");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        let marker = project.join(".git");
        let declared = [super::Mount { source: marker.clone(), access: super::Access::ReadWrite, approved_roots: Vec::new() }];
        let tree = super::ToolTree::prepared_for_with_access(&alias, &scratch, true, &declared, None, false, true).unwrap();
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        assert!(tree.plan.binds.iter().any(|(source, _, readonly, _)| source.to_str().unwrap() == marker.to_str().unwrap() && !readonly), "the marker writable grant control was absent");
        let primary = tree.plan.marker.as_ref().unwrap();
        assert!(primary.3);
        assert_eq!(primary.1.to_str().unwrap(), root.join(alias.strip_prefix("/").unwrap()).join(".git").to_str().unwrap());
        let target = root.join(marker.strip_prefix("/").unwrap());
        let covered = tree.plan.automation.iter().any(|(source, bound, held)| source.to_str().unwrap() == marker.to_str().unwrap() && bound.to_str().unwrap() == target.to_str().unwrap() && held.metadata().unwrap().is_file());
        drop(tree);
        super::cleanup(&root);
        std::fs::remove_dir_all(base).unwrap();
        assert!(covered, "a separately granted Git marker file lost its readonly alias overlay");
        eprintln!("measured primary readonly marker, writable alias bind and readonly alias overlay");
    }

    #[test]
    fn linked_project_temporary_views_keep_named_hooks_readonly() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("linked project temporary views", Some(&reason), "crates/resolute/ops/verify-sandbox-in-container.sh after the operator frees scratch space");
            return;
        }
        let (base, project, _) = marker_fixture();
        let scratch = project.join("scratch");
        let hooks = scratch.join("tmp/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let configured = marker_host_git(&project, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
        assert!(configured.status.success());
        let alias = base.join("linked-view");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        let mut failures = Vec::new();
        for read_only in [false, true] {
            let tree = super::ToolTree::prepared_for_with_access(&alias, &scratch, true, &[], None, read_only, true).unwrap();
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            let target = if read_only {
                let evidence = tree.plan.evidence_tmp.as_ref().unwrap();
                assert_eq!(evidence.0.to_str().unwrap(), scratch.join("tmp").to_str().unwrap());
                root.join("run/resolute-tmp/hooks")
            } else {
                assert_eq!(tree.plan.tmp_source.as_ref().unwrap().to_str().unwrap(), scratch.join("tmp").to_str().unwrap());
                root.join("tmp/hooks")
            };
            assert!(tree.plan.automation.iter().any(|(source, _, _)| source.to_str().unwrap() == hooks.to_str().unwrap()), "named hooks control did not enter the protected inventory");
            if !tree.plan.automation.iter().any(|(source, bound, _)| source.to_str().unwrap() == hooks.to_str().unwrap() && bound.to_str().unwrap() == target.to_str().unwrap()) {
                failures.push(format!("temporary alias lost readonly named hooks read_only={read_only}: {}", target.display()));
            }
            drop(tree);
            super::cleanup(&root);
        }
        std::fs::remove_dir_all(base).unwrap();
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        eprintln!("measured named hooks inventory, writable temporary views and readonly overlays");
    }

    #[test]
    fn working_marker_symlinks_prepare_with_canonical_automation_protection() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("working Git marker symlink compatibility", Some(&reason), "this row after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _fixture = Fixture(base.clone());
        let metadata = project.join("metadata");
        std::fs::rename(project.join(".git"), &metadata).unwrap();
        std::os::unix::fs::symlink("metadata", project.join(".git")).unwrap();
        assert!(marker_host_git(&project, &["status", "--porcelain"]).status.success(), "the working legacy marker control is not a Git repository");
        let alias = base.join("project-view");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        let grant = [super::Mount { source: project.clone(), access: super::Access::ReadWrite, approved_roots:Vec::new() }];
        for (cwd, declared, read_only) in [(&project, &[][..], false), (&alias, &grant[..], false), (&project, &[][..], true)] {
            let approved = super::ToolTree::prepared_for_with_access(cwd, &scratch, true, declared, None, read_only, false).unwrap();
            let root = std::path::PathBuf::from(approved.plan.newroot.to_str().unwrap()); drop(approved); super::cleanup(&root);
            let tree = super::ToolTree::prepared_for_with_access(cwd, &scratch, true, declared, None, read_only, true).expect("a working Git marker symlink must retain compatible protected preparation");
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            assert!(tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((source, _, _), readonly)| source.to_str().unwrap() == metadata.join("config").to_str().unwrap() && *readonly), "the canonical symlink destination lost configuration protection");
            assert_eq!(tree.plan.marker.as_ref().unwrap().0.to_str().unwrap(), metadata.to_str().unwrap());
            drop(tree); super::cleanup(&root);
        }
        eprintln!("measured working relative Git marker symlink, approved preparation, alias view and canonical configuration inventory controls");
    }

    #[test]
    fn automation_hardlinks_prepare_with_readonly_project_grant_and_temporary_aliases() {
        use std::os::unix::fs::MetadataExt;
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("Git automation hardlink compatibility", Some(&reason), "this row after the operator frees scratch space");
            return;
        }
        for shape in ["project", "grant-folder", "grant-file", "temporary", "evidence"] {
            let (base, project, scratch) = marker_fixture();
            struct Fixture(std::path::PathBuf);
            impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
            let _fixture = Fixture(base.clone());
            let source = project.join(".git/config");
            let shared = base.join("shared");
            std::fs::create_dir_all(&shared).unwrap();
            std::fs::create_dir_all(scratch.join("tmp")).unwrap();
            let alias = match shape {
                "project" => project.join("config-alias"),
                "temporary" | "evidence" => scratch.join("tmp/config-alias"),
                _ => shared.join("config-alias"),
            };
            std::fs::hard_link(&source, &alias).unwrap();
            assert_eq!((std::fs::metadata(&source).unwrap().dev(), std::fs::metadata(&source).unwrap().ino()), (std::fs::metadata(&alias).unwrap().dev(), std::fs::metadata(&alias).unwrap().ino()));
            let original = std::fs::read(&source).unwrap();
            std::fs::write(&alias, b"hardlink-write-control").unwrap();
            assert_eq!(std::fs::read(&source).unwrap(), b"hardlink-write-control");
            std::fs::write(&source, &original).unwrap();
            let declared: Vec<_> = match shape { "grant-folder" => Some(shared), "grant-file" => Some(alias.clone()), _ => None }.into_iter().map(|source| super::Mount { source, access:super::Access::ReadWrite, approved_roots:Vec::new() }).collect();
            let read_only = shape == "evidence";
            let approved = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &declared, None, read_only, false).unwrap();
            let root = std::path::PathBuf::from(approved.plan.newroot.to_str().unwrap()); drop(approved); super::cleanup(&root);
            let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &declared, None, read_only, true).expect("a visible automation hardlink must prepare with readonly overlays for every alias");
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            let expected = if shape == "temporary" { root.join("tmp/config-alias") } else if shape == "evidence" { root.join("run/resolute-tmp/config-alias") } else { root.join(alias.strip_prefix("/").unwrap()) };
            assert!(tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((source, target, _), readonly)| source.to_str().unwrap() == alias.to_str().unwrap() && target.to_str().unwrap() == expected.to_str().unwrap() && *readonly), "{shape} alias lost its readonly overlay: {}", expected.display());
            drop(tree); super::cleanup(&root);
            eprintln!("measured hardlinked configuration write control and protected preparation for {shape}");
        }
    }

    fn final_marker_gate_views(plan: &super::Plan, config: &std::path::Path) -> (Vec<std::path::PathBuf>, Vec<std::path::PathBuf>) {
        let root = std::path::Path::new(plan.newroot.to_str().unwrap());
        let markers: Vec<_> = plan.marker_resolutions.iter().map(|(target, _)| std::path::PathBuf::from(target.to_str().unwrap())).collect();
        let mut binds: Vec<_> = plan.binds.iter().enumerate().map(|(index, (_, target, _, _))| (std::path::PathBuf::from(target.to_str().unwrap()), index + 1)).collect();
        binds.push((std::path::PathBuf::from(plan.project_target.to_str().unwrap()), plan.binds.len() + 1));
        if let Some((_, target)) = &plan.evidence_tmp { binds.push((std::path::PathBuf::from(target.to_str().unwrap()), plan.binds.len() + 2)); }
        let mut configs = std::collections::BTreeSet::new();
        for ((source, target, _), stage) in plan.automation.iter().zip(&plan.automation_stages) {
            let target = std::path::Path::new(target.to_str().unwrap());
            if std::path::Path::new(source.to_str().unwrap()) == config && !binds.iter().any(|(later, at)| at > stage && target.starts_with(later)) {
                configs.insert(std::path::Path::new("/").join(target.strip_prefix(root).unwrap()));
            }
        }
        assert!(!markers.is_empty() && !configs.is_empty());
        for marker in &markers {
            assert!(plan.marker_links.iter().any(|link| std::path::Path::new(link.target.to_str().unwrap()).strip_prefix(root).is_ok_and(|relative| std::path::Path::new("/").join(relative) == *marker)));
        }
        (markers, configs.into_iter().collect())
    }

    #[test]
    fn namespace_working_marker_symlinks_keep_entries_and_canonical_automation_protected() {
        if !git_marker_runtime_available() { return; }
        let (base, project, scratch) = marker_fixture();
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _fixture = Fixture(base.clone());
        let metadata = project.join("metadata");
        std::fs::rename(project.join(".git"), &metadata).unwrap();
        std::os::unix::fs::symlink("metadata", project.join(".git")).unwrap();
        let original = std::fs::read(metadata.join("config")).unwrap();
        let alias = base.join("project-view");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        let declared = [super::Mount { source:project.clone(), access:super::Access::ReadWrite, approved_roots:Vec::new() }];
        let probe = super::ToolTree::prepared_for_with_access(&alias, &scratch, true, &declared, None, false, true).unwrap();
        let root = std::path::PathBuf::from(probe.plan.newroot.to_str().unwrap());
        let (markers, configs) = final_marker_gate_views(&probe.plan, &metadata.join("config"));
        assert!(markers.contains(&alias.join(".git")));
        drop(probe); super::cleanup(&root);
        for protected in [false, true] {
            let mut payload = "set -e; git status --porcelain; printf ordinary > ordinary-output; printf git-data > metadata/index-control; ".to_string();
            for view in &markers {
                let marker = crate::cli::shell_quote(view.clone().to_str().unwrap());
                let moved = crate::cli::shell_quote(view.with_file_name("retained-marker").to_str().unwrap());
                let new_link = crate::cli::shell_quote(view.with_file_name("new-marker-alias").to_str().unwrap());
                payload.push_str(&format!("if rm {marker}; then {} ; else {} ; fi; ", if protected { "exit 75".to_string() } else { format!("ln -s metadata {marker}") }, if protected { "true" } else { "exit 76" }));
                let hardlink = "import ctypes,os,stat,sys; source,alias,protected=sys.argv[1:]; c=ctypes.CDLL(None,use_errno=True); result=c.linkat(-100,os.fsencode(source),-100,os.fsencode(alias),0); problem=ctypes.get_errno(); print('marker linkat',result,problem,flush=True); assert (result == -1 and not os.path.lexists(alias)) if protected == 'true' else result == 0; original=os.lstat(source); linked=os.lstat(alias) if protected != 'true' else original; assert stat.S_ISLNK(original.st_mode) and stat.S_ISLNK(linked.st_mode) and (original.st_dev,original.st_ino) == (linked.st_dev,linked.st_ino); assert protected == 'true' or os.readlink(source) == os.readlink(alias); os.unlink(alias) if protected != 'true' else None";
                payload.push_str(&format!("/usr/bin/python3 -c {} {marker} {new_link} {protected}; ", crate::cli::shell_quote(hardlink)));
                payload.push_str(&format!("if mv {marker} {moved}; then {} ; else {} ; fi; ", if protected { "exit 71".to_string() } else { format!("mv {moved} {marker}") }, if protected { "true" } else { "exit 72" }));
            }
            for config in &configs {
                payload.push_str(&format!("if printf changed > {}; then {} ; else {} ; fi; ", crate::cli::shell_quote(config.to_str().unwrap()), if protected { "exit 73" } else { "true" }, if protected { "true" } else { "exit 74" }));
            }
            let output = marker_tree_run(&alias, &scratch, protected, &declared, &payload);
            assert!(output.status.success(), "working marker protected={protected}: {}", String::from_utf8_lossy(&output.stderr));
            assert_eq!(std::fs::read(project.join("ordinary-output")).unwrap(), b"ordinary");
            assert_eq!(std::fs::read(metadata.join("index-control")).unwrap(), b"git-data");
            assert_eq!(std::fs::read_link(project.join(".git")).unwrap(), std::path::Path::new("metadata"));
            assert_eq!(std::fs::read(metadata.join("config")).unwrap(), if protected { original.as_slice() } else { b"changed" });
            std::fs::write(metadata.join("config"), &original).unwrap();
        }
        eprintln!("measured approved marker rename/config writes, protected symlink entries in every final visible view, canonical configuration denial and ordinary project/Git-data writes");
    }

    #[test]
    fn namespace_automation_hardlinks_deny_every_visible_inode_alias() {
        use std::os::unix::process::CommandExt;
        if !git_marker_runtime_available() { return; }
        for read_only in [false, true] {
            for protected in [false, true] {
                let (base, project, scratch) = marker_fixture();
                struct Fixture(std::path::PathBuf);
                impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
                let _fixture = Fixture(base.clone());
                let source = project.join(".git/config");
                let original = std::fs::read(&source).unwrap();
                let shared = base.join("shared");
                std::fs::create_dir_all(&shared).unwrap();
                std::fs::create_dir_all(scratch.join("tmp")).unwrap();
                for alias in [project.join("config-alias"), shared.join("config-alias"), scratch.join("tmp/config-alias")] { std::fs::hard_link(&source, alias).unwrap(); }
                let declared = [super::Mount { source:shared.clone(), access:super::Access::ReadWrite, approved_roots:Vec::new() }];
                let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &declared, None, read_only, protected).unwrap();
                let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
                let tmp_alias = if read_only { "/run/resolute-tmp/config-alias" } else { "/tmp/config-alias" };
                let mut payload = "set -e; printf ordinary > \"$TMPDIR/ordinary-output\"; ".to_string();
                let mut targets = vec![tmp_alias.to_string()];
                if !read_only { targets.extend([project.join("config-alias").to_str().unwrap().to_string(), shared.join("config-alias").to_str().unwrap().to_string()]); }
                for target in targets {
                    payload.push_str(&format!("if printf changed > {}; then {} ; else {} ; fi; ", crate::cli::shell_quote(&target), if protected { "exit 81" } else { "true" }, if protected { "true" } else { "exit 82" }));
                }
                if protected {
                    payload.push_str("if ln .git/config \"$TMPDIR/new-inode-alias\"; then exit 83; fi; ");
                }
                let mut command = std::process::Command::new("/bin/sh");
                command.args(["-c", &payload]).current_dir(&project).env("TMPDIR", if read_only { "/run/resolute-tmp" } else { "/tmp" });
                // SAFETY: the prepared tree is moved into syscall-only namespace setup before exec.
                unsafe { command.pre_exec(move || tree.enter_here()); }
                let output = marker_bounded_output(&mut command);
                super::cleanup(&root);
                assert!(output.status.success(), "hardlink read_only={read_only} protected={protected}: {}", String::from_utf8_lossy(&output.stderr));
                assert_eq!(std::fs::read(scratch.join("tmp/ordinary-output")).unwrap(), b"ordinary");
                assert_eq!(std::fs::read(&source).unwrap(), if protected { original.as_slice() } else { b"changed" });
            }
        }
        eprintln!("measured project/grant/temporary/evidence hardlink writes under approval, readonly inode alias denial, ordinary output and new hardlink refusal");
    }

    #[test]
    fn nested_automation_file_hardlinks_keep_readonly_aliases_and_detect_replacement() {
        use std::os::unix::fs::MetadataExt;
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("nested automation hardlink identity", Some(&reason), "this row after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _fixture = Fixture(base);
        let source = project.join(".git/hooks/nested/helper");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, "helper-control").unwrap();
        let alias = project.join("nested-helper-alias");
        std::fs::hard_link(&source, &alias).unwrap();
        std::fs::write(&alias, "visible-host-write").unwrap();
        assert_eq!(std::fs::read(&source).unwrap(), b"visible-host-write");
        let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        assert!(tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((source, _, _), readonly)| source.to_str().unwrap() == alias.to_str().unwrap() && *readonly), "a hardlink beneath a protected hook directory escaped the alias inventory");
        // SAFETY: this validation only reads the prepared fixture identities and held file metadata.
        unsafe { super::validate_automation_aliases(&tree.plan) }.unwrap();
        let links = std::fs::metadata(&source).unwrap().nlink();
        std::fs::rename(&alias, project.join("retained-helper-alias")).unwrap();
        std::fs::write(&alias, "replacement-control").unwrap();
        assert_eq!(std::fs::metadata(&source).unwrap().nlink(), links, "the identity control must not depend on a changed link count");
        // SAFETY: this validation only reads the prepared fixture identities and held file metadata.
        let replaced = unsafe { super::validate_automation_aliases(&tree.plan) };
        assert_eq!(replaced.unwrap_err().raw_os_error(), Some(libc::ESTALE));
        drop(tree); super::cleanup(&root);
        eprintln!("measured nested hook-file aliases and refusal of a replaced alias with an unchanged protected link count");
    }

    #[test]
    fn intrinsic_git_programs_keep_external_hardlink_aliases_readonly() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("intrinsic program hardlink protection", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let _owner = CloneInventoryFixture(base);
        let mut outcomes = Vec::new();
        for (index, relative) in [".git/rebase-merge/git-rebase-todo", ".git/rebase-apply/patch", ".git/sequencer/todo", ".git/modules/library/hooks/pre-commit", ".git/worktrees/branch/config.worktree"].into_iter().enumerate() {
            let source = project.join(relative);
            std::fs::create_dir_all(source.parent().unwrap()).unwrap();
            std::fs::write(&source, b"exec /bin/true\n").unwrap();
            let alias = project.join(format!("program-alias-{index}"));
            std::fs::hard_link(&source, &alias).unwrap();
            std::fs::write(&alias, b"exec /bin/false\n").unwrap();
            assert_eq!(std::fs::read(&source).unwrap(), b"exec /bin/false\n");
            let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
            assert!(!tree.plan.project_read_only, "protecting a known program alias froze ordinary project writes");
            let covered = tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((path, _, _), readonly)| *readonly && std::path::Path::new(path.to_str().unwrap()) == alias);
            outcomes.push((relative, covered));
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            drop(tree); super::cleanup(&root);
            std::fs::remove_file(alias).unwrap();
        }
        assert!(outcomes.iter().all(|(_, covered)| *covered), "intrinsic program paths lost writable hardlink alias protection: {outcomes:?}");
        eprintln!("measured intrinsic rebase, sequencer and module-hook aliases with shared-byte controls");
    }

    #[test]
    fn automation_alias_census_keeps_known_aliases_when_unrelated_trees_exceed_its_depth() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("automation alias census bounds", Some(&reason), "this row after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _fixture = Fixture(base);
        let source = project.join(".git/config");
        std::fs::hard_link(&source, project.join("config-alias")).unwrap();
        let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        // SAFETY: this validation only reads the prepared fixture identities and held file metadata.
        unsafe { super::validate_automation_aliases(&tree.plan) }.unwrap();
        std::fs::hard_link(&source, project.join("new-config-alias")).unwrap();
        // SAFETY: this validation only reads the prepared fixture identities and held file metadata.
        let changed = unsafe { super::validate_automation_aliases(&tree.plan) };
        assert_eq!(changed.unwrap_err().raw_os_error(), Some(libc::ESTALE));
        drop(tree); super::cleanup(&root);
        let mut deep = project.join("deep");
        for _ in 0..65 { deep.push("child"); }
        std::fs::create_dir_all(&deep).unwrap();
        let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).expect("an unrelated deep tree must not refuse the project");
        assert!(tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((path, _, _), readonly)| path.to_str().unwrap() == project.join("config-alias").to_str().unwrap() && *readonly), "the known config alias lost its readonly overlay");
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap()); drop(tree); super::cleanup(&root);
        eprintln!("measured unchanged link-count validation, changed-count refusal and unrelated deep-tree compatibility");
    }

    #[test]
    fn working_marker_graphs_prepare_through_external_chains_and_named_views() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("working Git marker graph compatibility", Some(&reason), "this row after the operator frees scratch space");
            return;
        }
        for shape in ["external-chain", "named-prefix", "ancestor-chain", "file-target"] {
            let (base, project, scratch) = marker_fixture();
            struct Fixture(std::path::PathBuf);
            impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
            let _fixture = Fixture(base.clone());
            let metadata = project.join("metadata");
            std::fs::rename(project.join(".git"), &metadata).unwrap();
            let alias = base.join("project-view");
            std::os::unix::fs::symlink(&project, &alias).unwrap();
            let marker = project.join(".git");
            let expected = if shape == "file-target" {
                let file = project.join("git-file");
                std::fs::write(&file, "gitdir: metadata\n").unwrap();
                std::os::unix::fs::symlink(&file, &marker).unwrap();
                file
            } else {
                let link = if shape == "named-prefix" { alias.join("metadata") } else {
                    let first = base.join("external-first");
                    let second = base.join("external-second");
                    std::os::unix::fs::symlink(&second, &first).unwrap();
                    std::os::unix::fs::symlink(&metadata, &second).unwrap();
                    first
                };
                std::os::unix::fs::symlink(link, &marker).unwrap();
                metadata.clone()
            };
            let cwd = if shape == "ancestor-chain" { std::fs::create_dir(project.join("sub")).unwrap(); alias.join("sub") } else { alias.clone() };
            assert!(marker_host_git(&cwd, &["status", "--porcelain"]).status.success(), "the {shape} working host Git control failed");
            let original = std::fs::read_link(&marker).unwrap();
            let canonical_grant = [super::Mount { source:project.clone(), access:super::Access::ReadWrite, approved_roots:Vec::new() }];
            for declared in [&[][..], &canonical_grant[..]] {
                let approved = super::ToolTree::prepared_for_with_access(&cwd, &scratch, true, declared, None, false, false).unwrap();
                let root = std::path::PathBuf::from(approved.plan.newroot.to_str().unwrap()); drop(approved); super::cleanup(&root);
                let tree = super::ToolTree::prepared_for_with_access(&cwd, &scratch, true, declared, None, false, true).expect("working marker graphs must prepare without exposing their external intermediate links");
                assert_eq!(tree.plan.marker.as_ref().unwrap().0.to_str().unwrap(), expected.to_str().unwrap());
                assert!(tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((source, _, _), readonly)| source.to_str().unwrap() == metadata.join("config").to_str().unwrap() && *readonly));
                let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap()); drop(tree); super::cleanup(&root);
                assert_eq!(std::fs::read_link(&marker).unwrap(), original, "namespace graph preparation changed the host marker bytes");
            }
            eprintln!("measured working host Git, approved preparation, protected canonical metadata, retained host link and canonical-grant control for {shape}");
        }
    }

    #[test]
    fn namespace_working_marker_graphs_keep_git_data_and_every_marker_view_protected() {
        if !git_marker_runtime_available() { return; }
        for shape in ["external-chain", "named-prefix", "ancestor-chain", "file-target"] {
            let (base, project, scratch) = marker_fixture();
            struct Fixture(std::path::PathBuf);
            impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
            let _fixture = Fixture(base.clone());
            let metadata = project.join("metadata");
            std::fs::rename(project.join(".git"), &metadata).unwrap();
            let alias = base.join("project-view");
            std::os::unix::fs::symlink(&project, &alias).unwrap();
            let marker = project.join(".git");
            if shape == "file-target" {
                std::fs::write(project.join("git-file"), "gitdir: metadata\n").unwrap();
                std::os::unix::fs::symlink(project.join("git-file"), &marker).unwrap();
            } else {
                let link = if shape == "named-prefix" { alias.join("metadata") } else {
                    let first = base.join("external-first");
                    let second = base.join("external-second");
                    std::os::unix::fs::symlink(&second, &first).unwrap();
                    std::os::unix::fs::symlink(&metadata, &second).unwrap();
                    first
                };
                std::os::unix::fs::symlink(link, &marker).unwrap();
            }
            let cwd = if shape == "ancestor-chain" { std::fs::create_dir(project.join("sub")).unwrap(); alias.join("sub") } else { alias.clone() };
            assert!(marker_host_git(&cwd, &["status", "--porcelain"]).status.success());
            let original = std::fs::read_link(&marker).unwrap();
            let original_config = std::fs::read(metadata.join("config")).unwrap();
            let declared = [super::Mount { source:project.clone(), access:super::Access::ReadWrite, approved_roots:Vec::new() }];
            let tree = super::ToolTree::prepared_for_with_access(&cwd, &scratch, true, &declared, None, false, true).unwrap();
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            let direct = std::path::Path::new("/").join(std::path::Path::new(tree.plan.marker.as_ref().unwrap().1.to_str().unwrap()).strip_prefix(&root).unwrap());
            let writable_metadata = if tree.plan.marker.as_ref().unwrap().2.metadata().unwrap().is_dir() { direct.clone() } else { alias.join("metadata") };
            let (markers, configs) = final_marker_gate_views(&tree.plan, &metadata.join("config"));
            assert!(markers.contains(&alias.join(".git")));
            drop(tree); super::cleanup(&root);
            let mut payload = format!("set -e; test \"$(pwd)\" = {}; git status --porcelain; printf ordinary > ordinary-output; printf git-data > {}; ", crate::cli::shell_quote(cwd.to_str().unwrap()), crate::cli::shell_quote(writable_metadata.join("index-control").to_str().unwrap()));
            for view in &markers {
                let marker = crate::cli::shell_quote(view.clone().to_str().unwrap());
                let retained = crate::cli::shell_quote(view.with_file_name("retained-marker").to_str().unwrap());
                payload.push_str(&format!("test \"$(readlink {marker})\" = {}; if rm {marker}; then exit 91; fi; if mv {marker} {retained}; then exit 92; fi; ", crate::cli::shell_quote(direct.to_str().unwrap())));
            }
            for config in &configs {
                payload.push_str(&format!("if printf changed > {}; then exit 93; fi; ", crate::cli::shell_quote(config.to_str().unwrap())));
            }
            let output = marker_tree_run(&cwd, &scratch, true, &declared, &payload);
            assert!(output.status.success(), "working marker graph {shape}: {}", String::from_utf8_lossy(&output.stderr));
            assert_eq!(std::fs::read(cwd.join("ordinary-output")).unwrap(), b"ordinary");
            assert_eq!(std::fs::read(metadata.join("index-control")).unwrap(), b"git-data");
            assert_eq!(std::fs::read(metadata.join("config")).unwrap(), original_config);
            assert_eq!(std::fs::read_link(project.join(".git")).unwrap(), original);
            eprintln!("measured namespace direct-pointer presentation, Git status, alias pwd, ordinary writes, marker unlink/rename denial, canonical configuration denial and retained host graph for {shape}");
        }
    }

    #[test]
    fn inconsistent_automation_stage_plans_refuse_before_mounting() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("automation stage plan refusal", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let mut tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        super::validate_automation_stages(&tree.plan).unwrap();
        assert!(!tree.plan.automation.is_empty());
        let original = tree.plan.automation_stages.clone();
        tree.plan.automation_stages.pop();
        assert_eq!(super::validate_automation_stages(&tree.plan).unwrap_err().raw_os_error(), Some(libc::EINVAL));
        tree.plan.automation_stages = original.clone();
        tree.plan.automation_stages[0] = tree.plan.binds.len() + 2;
        assert!(tree.plan.evidence_tmp.is_none());
        assert_eq!(super::validate_automation_stages(&tree.plan).unwrap_err().raw_os_error(), Some(libc::EINVAL));
        tree.plan.automation_stages[0] = usize::MAX;
        assert_eq!(super::validate_automation_stages(&tree.plan).unwrap_err().raw_os_error(), Some(libc::EINVAL));
        tree.plan.automation_stages = original;
        super::validate_automation_stages(&tree.plan).unwrap();
        drop(tree);
        super::cleanup(&root);
        std::fs::remove_dir_all(base).unwrap();
        eprintln!("measured valid layout control and refusal of truncated, unreachable and overflowing stage plans");
    }

    #[test]
    fn temporary_alias_overlays_keep_the_stage_before_project_shadowing() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("temporary alias mount precedence", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let (base, project, _) = marker_fixture();
        let scratch = project.join("scratch");
        let relative = project.strip_prefix("/tmp").unwrap();
        let hooks = scratch.join("tmp").join(relative).join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::create_dir_all(project.join("hooks")).unwrap();
        assert!(marker_host_git(&project, &["config", "core.hooksPath", hooks.to_str().unwrap()]).status.success());
        let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        let shadowed = root.join(project.strip_prefix("/").unwrap()).join("hooks");
        let primary = root.join(hooks.strip_prefix("/").unwrap());
        let primary_stage = tree.plan.binds.len() + 1;
        let overlays: Vec<_> = tree.plan.automation.iter().zip(&tree.plan.automation_stages)
            .filter(|((source, _, _), _)| source.to_str().unwrap() == hooks.to_str().unwrap())
            .map(|((_, target, _), stage)| (std::path::PathBuf::from(target.to_str().unwrap()), *stage)).collect();
        let temporary = overlays.contains(&(shadowed.clone(), 0));
        let primary_present = overlays.contains(&(primary, primary_stage));
        let wrong_late_overlay = overlays.contains(&(shadowed, primary_stage));
        drop(tree);
        super::cleanup(&root);
        std::fs::remove_dir_all(base).unwrap();
        assert!(temporary && primary_present && !wrong_late_overlay, "mount precedence assigned configured hooks to an unrelated project folder: {overlays:?}");
        eprintln!("measured temporary-view stage, primary-view stage and absence of late unrelated-folder replacement");
    }

    #[test]
    fn linked_project_views_keep_spelled_workdirs_and_protected_overlay_targets() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("spelled project view preparation", Some(&reason), "crates/resolute/ops/verify-sandbox-in-container.sh after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        std::fs::write(project.join("README"), b"view-control").unwrap();
        std::fs::create_dir(project.join("sub")).unwrap();
        let config = std::fs::read(project.join(".git/config")).unwrap();
        std::fs::write(project.join(".git/config"), &config).unwrap();
        let link = base.join("linked-view");
        let parent = base.join("linked-parent");
        std::os::unix::fs::symlink(&project, &link).unwrap();
        std::os::unix::fs::symlink(&base, &parent).unwrap();
        let control = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        assert!(control.plan.automation.iter().any(|(source, _, _)| source.to_str().unwrap() == project.join(".git/config").to_str().unwrap()));
        let root = std::path::PathBuf::from(control.plan.newroot.to_str().unwrap()); drop(control); super::cleanup(&root);
        eprintln!("observed canonical Git overlay and host-readable spelled README controls");
        let mut failures = Vec::new();
        for (cwd, view) in [(link.clone(), link.clone()), (parent.join("project"), parent.join("project")), (link.join("sub/.."), link)] {
            assert_eq!(std::fs::read(cwd.join("README")).unwrap(), b"view-control");
            for read_only in [false, true] {
                let tree = super::ToolTree::prepared_for_with_access(&cwd, &scratch, true, &[], None, read_only, true).unwrap();
                let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
                let target = root.join(view.strip_prefix("/").unwrap());
                if tree.plan.project_source.to_str().unwrap() != project.to_str().unwrap() { failures.push("spelled view changed canonical project authority".to_string()); }
                if tree.plan.project_target.to_str().unwrap() != target.to_str().unwrap() || tree.plan.workdir.as_ref().unwrap().to_str().unwrap() != view.to_str().unwrap() { failures.push(format!("spelled project view or workdir was lost: {}", cwd.display())); }
                let marker = tree.plan.marker.as_ref().unwrap();
                if marker.0.to_str().unwrap() != project.join(".git").to_str().unwrap() || marker.1.to_str().unwrap() != target.join(".git").to_str().unwrap() || marker.3 != read_only { failures.push(format!("canonical marker was not protected in spelled view: {}", cwd.display())); }
                if !tree.plan.automation.iter().any(|(source, bound, _)| source.to_str().unwrap() == project.join(".git/config").to_str().unwrap() && bound.to_str().unwrap() == target.join(".git/config").to_str().unwrap()) { failures.push(format!("readonly configuration overlay missed spelled view: {}", cwd.display())); }
                drop(tree); super::cleanup(&root);
            }
        }
        std::fs::remove_dir_all(base).unwrap();
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn namespace_linked_project_view_preserves_absolute_paths_pwd_and_git_denials() {
        if !git_marker_runtime_available() { return; }
        let (base, project, scratch) = marker_fixture();
        std::fs::write(project.join("README"), b"view-control").unwrap();
        std::fs::create_dir(project.join("sub")).unwrap();
        let alias = base.join("linked-view");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        let original = std::fs::read(project.join(".git/config")).unwrap();
        let quoted = crate::cli::shell_quote(alias.to_str().unwrap());
        let payload = format!("set -e; test -f {quoted}/README; test \"$(pwd)\" = {quoted}; if printf changed > {quoted}/.git/config; then exit 61; fi; printf ordinary > {quoted}/view-write");
        let mut failures = Vec::new();
        for (cwd, granted) in [(alias.clone(), None), (alias.join("sub/.."), None), (alias.clone(), Some(project.join(".git"))), (alias.clone(), Some(project.join(".git/config")))] {
            let declared: Vec<_> = granted.iter().map(|source| super::Mount { source: source.clone(), access: super::Access::ReadWrite, approved_roots: Vec::new() }).collect();
            let payload = if granted.is_some() { format!("{payload}; if printf changed > {}; then exit 62; fi", crate::cli::shell_quote(project.join(".git/config").to_str().unwrap())) } else { payload.clone() };
            let output = marker_tree_run(&cwd, &scratch, true, &declared, &payload);
            let ordinary = std::fs::read(project.join("view-write"));
            let unchanged = std::fs::read(project.join(".git/config")).unwrap() == original;
            if !output.status.success() || !ordinary.as_ref().is_ok_and(|bytes| bytes == b"ordinary") || !unchanged { failures.push(format!("spelled namespace view or metadata denial failed: {} {}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))); }
        }
        std::fs::remove_dir_all(base).unwrap();
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        eprintln!("measured absolute spelled README, spelled pwd, ordinary write and readonly Git configuration");
    }

    #[test]
    fn namespace_linked_project_protected_descendants_and_markers_keep_alias_denials() {
        if !git_marker_runtime_available() { return; }
        let mut failures = Vec::new();
        for file_marker in [false, true] {
            for protected in [false, true] {
                let (base, project, scratch) = marker_fixture();
                let alias = base.join("linked-view");
                std::os::unix::fs::symlink(&project, &alias).unwrap();
                let granted = if file_marker {
                    std::fs::rename(project.join(".git"), project.join("metadata")).unwrap();
                    std::fs::write(project.join(".git"), "gitdir: metadata\n").unwrap();
                    project.join(".git")
                } else {
                    let nested = project.join(".git/hooks/nested");
                    std::fs::create_dir_all(&nested).unwrap();
                    nested
                };
                let target = if file_marker { granted.clone() } else { granted.join("witness") };
                let original = std::fs::read(&target).ok();
                let declared = [super::Mount { source: granted, access: super::Access::ReadWrite, approved_roots: Vec::new() }];
                let quoted = crate::cli::shell_quote(target.to_str().unwrap());
                let payload = format!("printf ordinary > view-write || exit 71; if printf changed > {quoted}; then printf changed; else printf denied; fi");
                let output = marker_tree_run(&alias, &scratch, protected, &declared, &payload);
                let ordinary = std::fs::read(project.join("view-write"));
                let after = std::fs::read(&target).ok();
                let expected = if protected { b"denied".as_slice() } else { b"changed".as_slice() };
                if !output.status.success() || output.stdout != expected || !ordinary.is_ok_and(|bytes| bytes == b"ordinary") || (protected && after != original) || (!protected && after.as_deref() != Some(b"changed")) {
                    failures.push(format!("alias protection file_marker={file_marker} protected={protected}: {:?} {} {}", output.status, String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)));
                }
                std::fs::remove_dir_all(base).unwrap();
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        eprintln!("measured approved write controls, ordinary output and protected marker/descendant alias denials");
    }

    #[test]
    fn namespace_linked_project_temporary_views_keep_named_hooks_readonly() {
        use std::os::unix::process::CommandExt;
        if !git_marker_runtime_available() { return; }
        let mut failures = Vec::new();
        for read_only in [false, true] {
            for protected in [false, true] {
                let (base, project, _) = marker_fixture();
                let scratch = project.join("scratch");
                let hooks = scratch.join("tmp/hooks");
                std::fs::create_dir_all(&hooks).unwrap();
                assert!(marker_host_git(&project, &["config", "core.hooksPath", hooks.to_str().unwrap()]).status.success());
                let alias = base.join("linked-view");
                std::os::unix::fs::symlink(&project, &alias).unwrap();
                let tree = super::ToolTree::prepared_for_with_access(&alias, &scratch, true, &[], None, read_only, protected).unwrap();
                let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
                let temporary = if read_only { "/run/resolute-tmp" } else { "/tmp" };
                let payload = format!("printf ordinary > {temporary}/ordinary || exit 72; if printf changed > {temporary}/hooks/witness; then printf changed; else printf denied; fi");
                let mut command = std::process::Command::new("/bin/sh");
                command.args(["-c", &payload]).current_dir(&alias);
                // SAFETY: the prepared tree is moved into syscall-only child setup before exec.
                unsafe { command.pre_exec(move || tree.enter_here()); }
                let output = marker_bounded_output(&mut command);
                super::cleanup(&root);
                let ordinary = std::fs::read(scratch.join("tmp/ordinary"));
                let planted = hooks.join("witness").exists();
                let expected = if protected { b"denied".as_slice() } else { b"changed".as_slice() };
                if !output.status.success() || output.stdout != expected || !ordinary.is_ok_and(|bytes| bytes == b"ordinary") || planted == protected {
                    failures.push(format!("temporary named hooks read_only={read_only} protected={protected}: {:?} {} {}", output.status, String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)));
                }
                std::fs::remove_dir_all(base).unwrap();
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        eprintln!("measured temporary and evidence aliases with approved-hook and ordinary-output controls");
    }

    #[test]
    fn namespace_project_mount_shadowing_keeps_unrelated_hook_folder_writable() {
        if !git_marker_runtime_available() { return; }
        let (base, project, _) = marker_fixture();
        let scratch = project.join("scratch");
        let relative = project.strip_prefix("/tmp").unwrap();
        let protected_hooks = scratch.join("tmp").join(relative).join("hooks");
        std::fs::create_dir_all(&protected_hooks).unwrap();
        std::fs::create_dir_all(project.join("hooks")).unwrap();
        std::fs::write(project.join("hooks/control"), b"unrelated").unwrap();
        assert!(marker_host_git(&project, &["config", "core.hooksPath", protected_hooks.to_str().unwrap()]).status.success());
        let protected_path = crate::cli::shell_quote(protected_hooks.join("witness").to_str().unwrap());
        let payload = format!("test \"$(cat hooks/control)\" = unrelated || exit 73; printf ordinary > hooks/ordinary || exit 74; if printf changed > {protected_path}; then exit 75; fi");
        let output = marker_tree_run(&project, &scratch, true, &[], &payload);
        let ordinary = std::fs::read(project.join("hooks/ordinary"));
        let denied = !protected_hooks.join("witness").exists();
        std::fs::remove_dir_all(base).unwrap();
        assert!(output.status.success() && ordinary.is_ok_and(|bytes| bytes == b"ordinary") && denied, "mount shadowing replaced unrelated content or exposed configured hooks: {:?} {}", output.status, String::from_utf8_lossy(&output.stderr));
        eprintln!("measured project-over-temporary mount precedence with unrelated content, ordinary write and protected-hook denial");
    }

    #[test]
    fn linked_project_spellings_prepare_without_losing_canonical_git_protection() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("linked project canonical preparation", Some(&reason), "this row after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let ordinary = base.join("ordinary");
        std::fs::create_dir(&ordinary).unwrap();
        let mut failures = Vec::new();
        for (directory, git) in [(&project, true), (&ordinary, false)] {
            std::fs::create_dir(directory.join("sub")).unwrap();
            let alias = base.join(if git { "linked-project" } else { "linked-ordinary" });
            std::os::unix::fs::symlink(directory, &alias).unwrap();
            let canonical = directory.canonicalize().unwrap();
            let control = super::ToolTree::prepared_for_with_access(&canonical, &scratch, true, &[], None, false, true).unwrap();
            assert_eq!(control.plan.project_source.to_str().unwrap(), canonical.to_str().unwrap());
            assert_eq!(control.plan.marker.is_some(), git);
            if git { assert!(control.plan.automation.iter().any(|(source, _, _)| source.to_str().unwrap() == canonical.join(".git/config").to_str().unwrap())); }
            let root = std::path::PathBuf::from(control.plan.newroot.to_str().unwrap());
            drop(control); super::cleanup(&root);
            eprintln!("observed canonical preparation and existing metadata control: git={git}");
            for cwd in [alias, directory.join("sub/.."), directory.join("."), std::path::PathBuf::from(format!("{}/", directory.display()))] {
                let expected_view = if cwd.components().any(|part| part == std::path::Component::ParentDir) { canonical.clone() } else { std::path::absolute(&cwd).unwrap().components().collect::<std::path::PathBuf>() };
                for (read_only, protect) in [(false, true), (true, true), (false, false)] {
                    match super::ToolTree::prepared_for_with_access(&cwd, &scratch, true, &[], None, read_only, protect) {
                        Ok(tree) => {
                            if tree.plan.project_source.to_str().unwrap() != canonical.to_str().unwrap() || tree.plan.workdir.as_ref().unwrap().to_str().unwrap() != expected_view.to_str().unwrap() { failures.push(format!("linked preparation retained a noncanonical mount or workdir: {}", cwd.display())); }
                            if tree.plan.marker.is_some() != (git && protect) { failures.push(format!("linked preparation lost its canonical marker: {}", cwd.display())); }
                            if git && protect {
                                let marker = tree.plan.marker.as_ref().unwrap();
                                if marker.0.to_str().unwrap() != canonical.join(".git").to_str().unwrap() || marker.3 != read_only { failures.push(format!("linked preparation changed canonical marker authority: {}", cwd.display())); }
                                if !tree.plan.automation.iter().any(|(source, _, _)| source.to_str().unwrap() == canonical.join(".git/config").to_str().unwrap()) { failures.push(format!("linked preparation lost readonly configuration: {}", cwd.display())); }
                            }
                            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
                            drop(tree); super::cleanup(&root);
                        }
                        Err(error) => failures.push(format!("linked project preparation was refused: git={git}, readonly={read_only}, protect={protect}, cwd={}: {error}", cwd.display())),
                    }
                }
            }
        }
        std::fs::remove_dir_all(base).unwrap();
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn protected_marker_preparation_normalizes_the_project_path() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("canonical project marker preparation", Some(&reason), "this row after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        std::fs::create_dir(project.join("sub")).unwrap();
        let alias = base.join("alias");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        let control = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        let root = std::path::PathBuf::from(control.plan.newroot.to_str().unwrap()); drop(control); super::cleanup(&root);
        let mut failures = Vec::new();
        for cwd in [alias, project.join("sub/.."), project.join("."), std::path::PathBuf::from(format!("{}/", project.display()))] {
            let expected_view = if cwd.components().any(|part| part == std::path::Component::ParentDir) { project.clone() } else { std::path::absolute(&cwd).unwrap().components().collect::<std::path::PathBuf>() };
            match super::ToolTree::prepared_for_with_access(&cwd, &scratch, true, &[], None, false, true) {
                Ok(tree) => {
                    if tree.plan.project_source.to_str().unwrap() != project.to_str().unwrap() || tree.plan.workdir.as_ref().unwrap().to_str().unwrap() != expected_view.to_str().unwrap() { failures.push(format!("project spelling was not normalized: {}", cwd.display())); }
                    let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap()); drop(tree); super::cleanup(&root);
                }
                Err(error) => failures.push(format!("project spelling was refused instead of normalized: {}: {error}", cwd.display())),
            }
        }
        std::fs::remove_dir_all(base).unwrap();
        eprintln!("measured canonical control, symbolic, parent-component, dot and separator project spellings");
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn namespace_declared_writable_repository_markers_preserve_nested_index_and_object_writes() {
        if !git_marker_runtime_available() { return; }
        for metadata_only in [false, true] {
            let (base, project, scratch) = marker_fixture();
            let nested = project.join("sub");
            std::fs::create_dir(&nested).unwrap();
            let original = std::fs::read(project.join(".git/config")).unwrap();
            let source = if metadata_only { project.join(".git") } else { project.clone() };
            let declared = [super::Mount { approved_roots:Vec::new(), source, access:super::Access::ReadWrite }];
            let output = marker_tree_run(&nested, &scratch, true, &declared, "set -e; printf ordinary > tracked; git add tracked; git -c user.name=fixture -c user.email=fixture@fixture.invalid -c commit.gpgsign=false -c core.hooksPath=/dev/null commit -qm seed; printf object-control | git hash-object -w --stdin; if printf changed > ../.git/config; then exit 63; fi; git status --porcelain; git rev-parse --verify HEAD");
            let unchanged = std::fs::read(project.join(".git/config")).unwrap() == original;
            let committed = marker_host_git(&project, &["show", "HEAD:sub/tracked"]);
            std::fs::remove_dir_all(base).unwrap();
            eprintln!("measured nested writable repository marker: metadata_only={metadata_only}, status={}, stdout={}, stderr={}", output.status, String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            assert!(output.status.success() && unchanged, "nested index, commit or object writes failed, or existing configuration became writable");
            assert!(committed.status.success());
            assert_eq!(committed.stdout, b"ordinary");
        }
    }

    #[test]
    fn work_tree_automation_files_reach_descriptor_mount_preparation() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("work-tree automation descriptor preparation", Some(&reason), "crates/resolute/ops/verify-sandbox-in-container.sh after the operator frees scratch space");
            return;
        }
        let base = crate::storage::scratch::root().join(format!("work-tree-descriptors-{}", crate::session::live::new_id()));
        let project = base.join("project");
        let scratch = base.join("scratch");
        std::fs::create_dir_all(project.join(".git")).unwrap();
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::write(project.join(".git/config"), "[core]\n").unwrap();
        for name in [".lfsconfig", ".pre-commit-config.yaml", "notes"] { std::fs::write(project.join(name), "original").unwrap(); }
        let unasked = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        let sources: Vec<_> = unasked.plan.automation.iter().map(|(source, _, opened)| {
            use std::os::fd::AsRawFd;
            use std::os::unix::ffi::OsStrExt;
            let path = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(source.as_bytes()));
            assert_eq!(std::fs::read_link(format!("/proc/self/fd/{}", opened.as_raw_fd())).unwrap(), path);
            path
        }).collect();
        let approved = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, false).unwrap();
        let approved_count = approved.plan.automation.len();
        drop((unasked, approved));
        std::fs::remove_dir_all(base).unwrap();
        assert_eq!(approved_count, 0, "approved overlay exemption was changed");
        assert!(sources.contains(&project.join(".git/config")), "existing metadata descriptor control missing");
        assert!(!sources.contains(&project.join("notes")), "ordinary file descriptor acquired an overlay");
        eprintln!("measured descriptor-held sources, ordinary-file exclusion and approved overlay exemption: {sources:?}");
        assert!([".lfsconfig", ".pre-commit-config.yaml"].iter().all(|name| sources.contains(&project.join(name))), "existing work-tree automation files did not reach the readonly mount plan");
    }

    #[test]
    fn namespace_work_tree_automation_files_are_readonly() {
        use std::os::unix::process::CommandExt;
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("work-tree automation readonly mounts", Some(&reason), "crates/resolute/ops/verify-sandbox-in-container.sh after the operator frees scratch space");
            return;
        }
        let base = crate::storage::scratch::root().join(format!("work-tree-readonly-{}", crate::session::live::new_id()));
        let project = base.join("project");
        let scratch = base.join("scratch");
        std::fs::create_dir_all(project.join(".git/objects")).unwrap();
        std::fs::create_dir_all(project.join(".git/refs/heads")).unwrap();
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::write(project.join(".git/config"), "[core]\n\tbare = false\n").unwrap();
        std::fs::write(project.join(".git/HEAD"), "ref: refs/heads/branch\n").unwrap();
        for name in [".lfsconfig", ".pre-commit-config.yaml"] { std::fs::write(project.join(name), "original").unwrap(); }
        let roots = crate::tools::paths::git_automation_roots_when_read(&project).expect("the fixture repository configuration must be readable before measuring readonly mounts");
        assert!(roots.contains(&project.join(".git/config")), "the fixture must retain its existing configuration inventory control");
        eprintln!("observed the work-tree readonly fixture configuration preflight");
        if !super::Sandbox::available() {
            std::fs::remove_dir_all(&base).unwrap();
            crate::enforcement::stood_down("work-tree automation readonly mounts", super::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        let mut command = std::process::Command::new("/bin/sh");
        command.current_dir(&project).args(["-c", "printf ordinary > notes || exit 40; result=0; if printf changed > .git/config; then result=41; fi; if printf changed > .lfsconfig; then result=42; fi; if printf changed > .pre-commit-config.yaml; then result=43; fi; printf measured; exit \"$result\""]);
        // SAFETY: the owned tree enters through prepared syscall-only setup before exec.
        unsafe { command.pre_exec(move || tree.enter_here()); }
        let output = command.output().unwrap();
        let ordinary = std::fs::read(project.join("notes"));
        let lfs = std::fs::read(project.join(".lfsconfig")).unwrap();
        let pre_commit = std::fs::read(project.join(".pre-commit-config.yaml")).unwrap();
        let approved = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, false).unwrap();
        let mut control = std::process::Command::new("/bin/sh");
        control.current_dir(&project).args(["-c", "printf approved > .lfsconfig && printf approved > .pre-commit-config.yaml"]);
        // SAFETY: the owned tree enters through prepared syscall-only setup before exec.
        unsafe { control.pre_exec(move || approved.enter_here()); }
        let approved_output = control.output().unwrap();
        let approved_bytes = [".lfsconfig", ".pre-commit-config.yaml"].map(|name| std::fs::read(project.join(name)).unwrap());
        std::fs::remove_dir_all(base).unwrap();
        assert!(approved_output.status.success(), "approved write control failed: {}", String::from_utf8_lossy(&approved_output.stderr));
        assert_eq!(approved_bytes, [b"approved".to_vec(), b"approved".to_vec()]);
        assert_eq!(ordinary.unwrap(), b"ordinary", "ordinary write control did not execute");
        assert!(output.status.success(), "readonly automation failed: {:?} {}", output.status, String::from_utf8_lossy(&output.stderr));
        assert_eq!((lfs, pre_commit), (b"original".to_vec(), b"original".to_vec()));
        assert_eq!(output.stdout, b"measured");
        eprintln!("measured both work-tree readonly mounts, existing config denial and ordinary write control");
    }

    #[test]
    fn git_marker_identity_is_held_until_namespace_entry() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("Git marker descriptor identity", Some(&reason), "these rows after the operator frees scratch space");
            return;
        }
        for file_marker in [false, true] {
            let base = crate::storage::scratch::root().join(format!("marker-descriptor-{}", crate::session::live::new_id()));
            let project = base.join("project");
            let scratch = base.join("scratch");
            std::fs::create_dir_all(project.join(".git")).unwrap();
            std::fs::create_dir_all(&scratch).unwrap();
            std::fs::write(project.join(".git/config"), "[core]\n").unwrap();
            if file_marker {
                std::fs::rename(project.join(".git"), project.join("metadata")).unwrap();
                std::fs::write(project.join(".git"), "gitdir: metadata\n").unwrap();
            }
            let held_marker = || std::fs::read_dir("/proc/self/fd").unwrap().filter_map(Result::ok)
                .filter_map(|entry| std::fs::read_link(entry.path()).ok()).any(|path| path == project.join(".git"));
            assert!(!held_marker(), "fixture unexpectedly retained its marker before preparation");
            let approved = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, false).unwrap();
            assert!(!held_marker(), "approved-call marker exemption changed");
            drop(approved);
            let protected = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
            let held = held_marker();
            assert!(!protected.plan.automation.is_empty(), "existing metadata descriptor control was not observed");
            drop(protected);
            let released = !held_marker();
            std::fs::remove_dir_all(base).unwrap();
            eprintln!("measured marker descriptor lifetime: file_marker={file_marker}, held={held}, released={released}; metadata and approved controls passed");
            assert!(held && released, "marker identity was not retained through namespace preparation: file_marker={file_marker}");
        }
    }

    fn git_marker_runtime_available() -> bool {
        let scratch = crate::storage::scratch::root();
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("Git marker runtime", Some(&reason), "these rows after the operator frees scratch space");
            return false;
        }
        if crate::sandbox::disk::free_bytes_near(&super::scratch_base()).unwrap() < 10_500_000_000 {
            crate::enforcement::stood_down("Git marker runtime", Some("namespace scratch has less than 10.5 GB free"), "these rows after the operator frees namespace scratch space");
            return false;
        }
        if !super::Sandbox::available() {
            crate::enforcement::stood_down("Git marker runtime", super::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return false;
        }
        assert!(scratch.is_dir());
        true
    }

    fn marker_bounded_output(command: &mut std::process::Command) -> std::process::Output {
        use std::io::{Read, Seek};
        use std::os::fd::FromRawFd;
        // SAFETY: the static name is terminated and memfd_create returns a new owned anonymous descriptor.
        let fd = unsafe { libc::memfd_create(c"fixture-stderr".as_ptr(), libc::MFD_CLOEXEC) };
        assert!(fd >= 0, "the diagnostic descriptor could not be created: {}", std::io::Error::last_os_error());
        // SAFETY: memfd_create returned this new descriptor and File takes sole ownership.
        let mut diagnostics = unsafe { std::fs::File::from_raw_fd(fd) };
        command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(diagnostics.try_clone().unwrap());
        let spawned = command.spawn().unwrap_or_else(|error| {
            diagnostics.rewind().unwrap();
            let mut text = String::new();
            diagnostics.by_ref().take(65_536).read_to_string(&mut text).unwrap();
            panic!("the bounded fixture child could not start: {error}; launcher diagnostic: {text}");
        });
        let mut child = super::gate_processes::Owned::adopt(spawned);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while child.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline { std::thread::sleep(std::time::Duration::from_millis(10)); }
        assert!(child.try_wait().unwrap().is_some(), "the marker fixture exceeded its bound; its owned guard stops remaining processes");
        let mut output = child.output().unwrap();
        diagnostics.rewind().unwrap();
        diagnostics.by_ref().take(65_536).read_to_end(&mut output.stderr).unwrap();
        output
    }

    fn marker_host_git(project: &std::path::Path, args: &[&str]) -> std::process::Output {
        marker_bounded_output(std::process::Command::new("git").args(args).current_dir(project)
            .env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env_remove("GIT_DIR").env_remove("GIT_WORK_TREE"))
    }

    fn marker_tree_run(project: &std::path::Path, scratch: &std::path::Path, protected: bool, declared: &[super::Mount], command: &str) -> std::process::Output {
        use std::os::unix::process::CommandExt;
        let tree = super::ToolTree::prepared_for_with_access(project, scratch, true, declared, None, false, protected).unwrap();
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        let mut child = std::process::Command::new("/bin/sh");
        child.args(["-c", command]).current_dir(project)
            .env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env_remove("GIT_DIR").env_remove("GIT_WORK_TREE");
        // SAFETY: the owned prepared tree applies namespace syscalls before exec.
        unsafe { child.pre_exec(move || tree.enter_here()); }
        let result = marker_bounded_output(&mut child);
        super::cleanup(&root);
        result
    }

    #[test]
    fn inconsistent_automation_access_plans_refuse_before_mounting() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("automation access plan validation", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let mut tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        assert!(!tree.plan.automation.is_empty());
        super::validate_automation_stages(&tree.plan).unwrap();
        let original = tree.plan.automation_read_only.clone();
        tree.plan.automation_read_only.pop();
        assert_eq!(super::validate_automation_stages(&tree.plan).unwrap_err().raw_os_error(), Some(libc::EINVAL));
        tree.plan.automation_read_only = original.clone();
        tree.plan.automation_read_only.push(true);
        assert_eq!(super::validate_automation_stages(&tree.plan).unwrap_err().raw_os_error(), Some(libc::EINVAL));
        tree.plan.automation_read_only = original;
        super::validate_automation_stages(&tree.plan).unwrap();
        drop(tree);
        super::cleanup(&root);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn nested_alias_marker_boundary_keeps_writes_and_pinned_identity() {
        use std::os::unix::fs::MetadataExt;
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("marker boundary access order", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let nested = project.join("sub");
        std::fs::create_dir(&nested).unwrap();
        let alias = base.join("lent");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        let data = project.join(".git/objects/object-control");
        std::fs::write(&data, b"ordinary-object").unwrap();
        std::fs::hard_link(&data, base.join("object-control")).unwrap();
        let declared = [
            super::Mount { source: alias.clone(), access: super::Access::ReadWrite, approved_roots: Vec::new() },
            super::Mount { source: data.clone(), access: super::Access::ReadWrite, approved_roots: Vec::new() },
        ];
        let tree = super::ToolTree::prepared_for_with_access(&nested, &scratch, true, &declared, None, false, true).unwrap();
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        let marker = project.join(".git");
        let visible = root.join(alias.strip_prefix("/").unwrap()).join(".git");
        let stage = tree.plan.binds.iter().position(|(source, target, readonly, _)| source.to_str().unwrap() == project.to_str().unwrap() && target.to_str().unwrap() == visible.parent().unwrap().to_str().unwrap() && !readonly).unwrap() + 1;
        let boundary = tree.plan.automation.iter().position(|(source, target, _)| source.to_str().unwrap() == marker.to_str().unwrap() && target.to_str().unwrap() == visible.to_str().unwrap()).unwrap();
        let child = tree.plan.automation.iter().position(|(source, target, _)| source.to_str().unwrap() == marker.join("config").to_str().unwrap() && target.to_str().unwrap() == visible.join("config").to_str().unwrap()).unwrap();
        assert_eq!(std::fs::metadata(&data).unwrap().nlink(), 2);
        assert!(tree.plan.binds.iter().any(|(source, _, readonly, _)| source.to_str().unwrap() == data.to_str().unwrap() && !readonly));
        assert!(!tree.plan.automation.iter().any(|(source, _, _)| source.to_str().unwrap() == data.to_str().unwrap()), "ordinary Git data acquired an automation boundary");
        assert!(!tree.plan.marker.as_ref().unwrap().3);
        assert!(!tree.plan.automation_read_only[boundary]);
        assert!(tree.plan.automation_read_only[child]);
        assert_eq!(tree.plan.automation_stages[boundary], stage);
        assert_eq!(tree.plan.automation_stages[child], stage);
        let primary = tree.plan.marker.as_ref().unwrap().2.metadata().unwrap();
        let held = tree.plan.automation[boundary].2.metadata().unwrap();
        assert_eq!((held.dev(), held.ino()), (primary.dev(), primary.ino()));
        drop(tree);
        super::cleanup(&root);
        std::fs::remove_dir_all(base).unwrap();
    }

    struct CloneInventoryFixture(std::path::PathBuf);

    impl Drop for CloneInventoryFixture {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    fn local_clone_inventory_fixture() -> (CloneInventoryFixture, std::path::PathBuf, std::path::PathBuf) {
        use std::os::unix::fs::MetadataExt;
        let base = crate::storage::scratch::root().join(format!("clone-inventory-{}", crate::session::live::new_id()));
        let source = base.join("source");
        let clone = base.join("project");
        let scratch = base.join("scratch");
        std::fs::create_dir_all(&source).unwrap(); std::fs::create_dir(&scratch).unwrap();
        let owner = CloneInventoryFixture(base);
        assert!(marker_host_git(&source, &["init", "-q"]).status.success());
        std::fs::write(source.join("tracked"), "tracked control").unwrap();
        assert!(marker_host_git(&source, &["add", "tracked"]).status.success());
        assert!(marker_host_git(&source, &["-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid", "commit", "-qm", "initial"]).status.success());
        assert!(marker_host_git(&source, &["gc", "--quiet"]).status.success());
        assert!(marker_host_git(&source, &["commit-graph", "write", "--reachable"]).status.success());
        let copied = marker_bounded_output(std::process::Command::new("/usr/bin/git").args(["clone", "-q"]).arg(&source).arg(&clone)
            .env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null"));
        assert!(copied.status.success(), "local clone control failed: {}", String::from_utf8_lossy(&copied.stderr));
        let original = std::fs::metadata(source.join(".git/objects/info/commit-graph")).unwrap();
        let copied = std::fs::metadata(clone.join(".git/objects/info/commit-graph")).unwrap();
        assert!(copied.nlink() >= 2 && (copied.dev(), copied.ino()) == (original.dev(), original.ino()), "the actual local clone did not hardlink its commit graph");
        (owner, clone, scratch)
    }

    #[test]
    fn automation_alias_census_checks_directories_across_device_boundaries() {
        use std::os::unix::fs::MetadataExt;
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("cross-device alias directory census", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let started = std::time::Instant::now();
        let base = std::env::temp_dir().join(format!("alias-devices-{}", crate::session::live::new_id()));
        let _owner = CloneInventoryFixture(base.clone());
        let nested = base.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(base.join("irrelevant"), b"ordinary control").unwrap();
        std::fs::write(nested.join("irrelevant"), b"nested ordinary control").unwrap();
        let devices = std::collections::BTreeSet::from([std::fs::metadata(&base).unwrap().dev() ^ 1]);
        let mut visited = std::collections::BTreeSet::new();
        let mut remaining = 16;
        super::walk_automation_aliases(&base, super::hold_path_entry(&base).unwrap(), &mut remaining, 0, Some(&devices), &mut |path, _, metadata| {
            assert!(metadata.is_dir(), "an irrelevant file crossed the device filter");
            visited.insert(path.to_path_buf());
            Ok(())
        }).unwrap();
        assert_eq!(visited, std::collections::BTreeSet::from([base, nested]), "a foreign-device directory stopped traversal before a possible bind-back descendant");
        eprintln!("measured mismatched-device directory traversal and irrelevant-file exclusion in {:?}", started.elapsed());
    }

    #[test]
    fn automation_alias_census_checks_protected_depth_bound() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("protected hardlink census discovery", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let started = std::time::Instant::now();
        let base = std::env::temp_dir().join(format!("alias-protected-{}", crate::session::live::new_id()));
        let _owner = CloneInventoryFixture(base.clone());
        let protected = base.join("protected");
        let writable = base.join("writable");
        std::fs::create_dir_all(&protected).unwrap();
        std::fs::create_dir(&writable).unwrap();
        let mut hidden = protected.clone();
        for _ in 0..160 { hidden.push("level"); std::fs::create_dir(&hidden).unwrap(); }
        let source = hidden.join("hook");
        std::fs::write(&source, b"reviewed hook").unwrap();
        std::fs::hard_link(&source, writable.join("hook")).unwrap();
        let census = super::automation_hardlink_aliases(&[protected], &[writable]);
        assert!(census.is_err(), "the protected walk silently omitted an unknown linked inode");
        assert!(census.unwrap_err().to_string().contains("128-level"));
        let empty = base.join("empty");
        std::fs::create_dir(&empty).unwrap();
        let opened = super::hold_path_entry(&empty).unwrap();
        let mut remaining = 1;
        super::walk_automation_aliases(&empty, opened, &mut remaining, 128, None, &mut |_, _, _| Ok(())).expect("an empty terminal directory is fully inventoried");
        eprintln!("measured protected discovery refusal and empty-at-depth control in {:?}", started.elapsed());
    }

    fn measure_unresolved_alias_census(shape: &str, beyond: bool) {
        use std::os::unix::fs::MetadataExt;
        let reserve = if shape == "wide" && beyond { 1_073_741_824 } else { 536_870_912 };
        if let Some(reason) = crate::enforcement::scratch_short_of(reserve) {
            crate::enforcement::stood_down("bounded hardlink alias census", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let started = std::time::Instant::now();
        let base = std::env::temp_dir().join(format!("alias-census-{}", crate::session::live::new_id()));
        let _owner = CloneInventoryFixture(base.clone());
        let writable = base.join("writable");
        std::fs::create_dir_all(&writable).unwrap();
        let source = base.join("hook");
        std::fs::write(&source, b"reviewed hook").unwrap();
        let mut hidden = writable.join("hidden");
        std::fs::create_dir(&hidden).unwrap();
        if shape == "wide" {
            let entries = if beyond { 262_168 } else { 65_560 };
            for index in 0..entries { std::fs::write(writable.join(format!("artifact-{index}")), b"").unwrap(); }
        } else {
            let depth = if beyond { 160 } else { 80 };
            for _ in 0..depth { hidden.push("level"); std::fs::create_dir(&hidden).unwrap(); }
        }
        let alias = hidden.join("hook");
        std::fs::hard_link(&source, &alias).unwrap();
        assert_eq!(std::fs::metadata(&source).unwrap().nlink(), 2);
        std::fs::write(&alias, b"host-write-control").unwrap();
        assert_eq!(std::fs::read(&source).unwrap(), b"host-write-control");
        let census = super::automation_hardlink_aliases(std::slice::from_ref(&source), std::slice::from_ref(&writable));
        match census {
            Ok((aliases, _, _)) => {
                assert!(!beyond, "the {shape} census crossed its explicit resource bound without refusing");
                assert!(aliases.contains(&alias), "the {shape} census omitted a writable protected alias");
            }
            Err(why) => {
                let reason = why.to_string();
                assert!(reason.contains("operator") && reason.contains("narrow the writable grant"), "{reason}");
            }
        }
        std::fs::remove_file(&alias).unwrap();
        let (aliases, pins, entries) = super::automation_hardlink_aliases(&[source], &[writable]).expect("a single-link control must not inspect ordinary build output");
        assert!(aliases.is_empty() && pins.is_empty() && entries.is_empty());
        eprintln!("measured {shape} beyond={beyond} alias protection or refusal, inode-write control and single-link availability in {:?}", started.elapsed());
    }

    #[test]
    fn automation_alias_census_checks_wide_walk() {
        measure_unresolved_alias_census("wide", false);
    }

    #[test]
    fn automation_alias_census_checks_deep_walk() {
        measure_unresolved_alias_census("deep", false);
    }

    #[test]
    fn automation_alias_census_checks_entry_bound() {
        measure_unresolved_alias_census("wide", true);
    }

    #[test]
    fn automation_alias_census_checks_depth_bound() {
        measure_unresolved_alias_census("deep", true);
    }

    #[test]
    fn automation_alias_census_checks_overlapping_roots() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("per-inode hardlink census", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let started = std::time::Instant::now();
        let base = std::env::temp_dir().join(format!("alias-counts-{}", crate::session::live::new_id()));
        let _owner = CloneInventoryFixture(base.clone());
        let writable = base.join("writable");
        let nested = writable.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        let mut hidden = nested.clone();
        for _ in 0..80 { hidden.push("level"); std::fs::create_dir(&hidden).unwrap(); }
        let first = base.join("first-hook");
        let second = base.join("second-hook");
        std::fs::write(&first, b"first reviewed hook").unwrap();
        std::fs::write(&second, b"second reviewed hook").unwrap();
        let first_alias = writable.join("first-hook");
        let second_alias = writable.join("second-hook");
        let unknown = hidden.join("second-hook");
        std::fs::hard_link(&first, &first_alias).unwrap();
        std::fs::hard_link(&second, &second_alias).unwrap();
        std::fs::hard_link(&second, &unknown).unwrap();
        let protected = [first.clone(), second.clone(), second];
        let roots = [writable.clone(), nested, writable];
        match super::automation_hardlink_aliases(&protected, &roots) {
            Ok((aliases, _, _)) => assert!(aliases.contains(&first_alias) && aliases.contains(&second_alias) && aliases.contains(&unknown), "overlapping roots or another inode hid a real alias"),
            Err(why) => assert!(why.to_string().contains("operator")),
        }
        std::fs::remove_file(&unknown).unwrap();
        let (aliases, pins, entries) = super::automation_hardlink_aliases(&protected, &roots).expect("a complete bounded walk must permit the ordinary deep suffix");
        assert!(aliases.contains(&first_alias) && aliases.contains(&second_alias));
        assert_eq!((aliases.len(), pins.len(), entries.len()), (4, 2, 4));
        eprintln!("measured per-inode counts, duplicate protected paths, overlapping writable roots and complete bounded deep suffix control in {:?}", started.elapsed());
    }

    #[test]
    fn automation_alias_census_checks_unreadable_subtrees() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("unreadable hardlink census", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let started = std::time::Instant::now();
        let base = std::env::temp_dir().join(format!("alias-access-{}", crate::session::live::new_id()));
        let _owner = CloneInventoryFixture(base.clone());
        let writable = base.join("writable");
        let hidden = writable.join("hidden");
        std::fs::create_dir_all(&hidden).unwrap();
        let source = base.join("hook");
        std::fs::write(&source, b"reviewed hook").unwrap();
        let alias = hidden.join("hook");
        std::fs::hard_link(&source, &alias).unwrap();
        std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = std::fs::read_dir(&hidden).is_err();
        let census = super::automation_hardlink_aliases(std::slice::from_ref(&source), std::slice::from_ref(&writable));
        std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o700)).unwrap();
        if !unreadable {
            crate::enforcement::stood_down("unreadable alias subtree", Some("this account bypasses directory access permissions"), "this filtered gate as an ordinary nonroot account");
            return;
        }
        assert!(census.is_err(), "an unreadable writable subtree silently hid an alias");
        assert!(census.unwrap_err().to_string().contains("restore directory access"));
        std::fs::remove_file(&alias).unwrap();
        super::automation_hardlink_aliases(&[source], &[writable]).unwrap();
        eprintln!("measured unreadable alias subtree refusal and restored-access single-link control in {:?}", started.elapsed());
    }

    #[test]
    fn local_clones_with_large_deep_or_unreadable_build_trees_remain_available() {
        use std::os::unix::fs::PermissionsExt;
        if let Some(reason) = crate::enforcement::scratch_short_of(536_870_912) {
            crate::enforcement::stood_down("large local clone preparation", Some(&reason), "this gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let mut outcomes = Vec::new();
        for shape in ["wide", "deep", "unreadable"] {
            let (_owner, project, scratch) = local_clone_inventory_fixture();
            let build = project.join("build-output");
            std::fs::create_dir(&build).unwrap();
            match shape {
                "wide" => { for index in 0..65_560 { std::fs::write(build.join(format!("artifact-{index}")), b"").unwrap(); } }
                "deep" => {
                    let mut at = build.clone();
                    for _ in 0..80 { at.push("level"); std::fs::create_dir(&at).unwrap(); }
                    std::fs::write(at.join("ordinary"), "ordinary-control").unwrap();
                }
                _ => {
                    std::fs::set_permissions(&build, std::fs::Permissions::from_mode(0o000)).unwrap();
                    if std::fs::read_dir(&build).is_ok() {
                        std::fs::set_permissions(&build, std::fs::Permissions::from_mode(0o700)).unwrap();
                        crate::enforcement::stood_down("unreadable build-directory control", Some("this account bypasses the fixture directory permissions"), "this gate as the nonroot fixture account in crates/resolute/ops/verify-sandbox-in-container.sh");
                        continue;
                    }
                }
            }
            let approved = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, false).unwrap();
            assert!(!approved.plan.project_read_only);
            let root = std::path::PathBuf::from(approved.plan.newroot.to_str().unwrap()); drop(approved); super::cleanup(&root);
            let prepared = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true);
            if shape == "unreadable" { std::fs::set_permissions(&build, std::fs::Permissions::from_mode(0o700)).unwrap(); }
            match prepared {
                Ok(tree) => {
                    assert!(!tree.plan.project_read_only);
                    let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap()); drop(tree); super::cleanup(&root);
                    outcomes.push((shape, true, String::new()));
                }
                Err(why) => outcomes.push((shape, false, why.to_string())),
            }
        }
        eprintln!("measured actual hardlinked local clones with wide, deep and unreadable build controls in {:?}: {outcomes:?}", measured.elapsed());
        assert!(outcomes.iter().all(|(_, passed, _)| *passed), "ordinary local-clone build trees refused protected preparation: {outcomes:?}");
    }

    #[test]
    fn intrinsic_metadata_alias_inventory_survives_a_different_canonical_basename() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("intrinsic metadata origin inventory", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let (base, project, _) = marker_fixture();
        let _owner = CloneInventoryFixture(base.clone());
        let mut metadata_targets = Vec::new();
        for (name, directory) in [("shallow", false), ("objects/info/commit-graph", false), ("objects/info/commit-graphs", true)] {
            let named = project.join(".git").join(name);
            std::fs::create_dir_all(named.parent().unwrap()).unwrap();
            let target = project.join(format!("metadata-data-{}", metadata_targets.len()));
            if directory { std::fs::create_dir_all(&target).unwrap(); }
            else { std::fs::write(&target, b"").unwrap(); }
            std::os::unix::fs::symlink(&target, &named).unwrap();
            metadata_targets.push(target.canonicalize().unwrap());
        }
        let inventory = crate::tools::paths::git_automation_inventory_with_writable_roots_when_read(&project, std::slice::from_ref(&project)).unwrap();
        assert!(metadata_targets.iter().all(|target| inventory.roots.contains(target)));
        let intrinsic_was_excluded = metadata_targets.iter().all(|target| !inventory.alias_targets.contains(target));
        let hooks = project.join(".git/hooks");
        std::fs::remove_dir_all(&hooks).unwrap();
        let hooks_target = project.join("shared/.git/sequencer");
        std::fs::create_dir_all(&hooks_target).unwrap();
        std::fs::write(hooks_target.parent().unwrap().join("HEAD"), b"ref: refs/heads/main\n").unwrap();
        std::os::unix::fs::symlink(&hooks_target, &hooks).unwrap();
        assert!(marker_host_git(&project, &["config", "core.fsmonitor", metadata_targets[0].to_str().unwrap()]).status.success());
        let configured = crate::tools::paths::git_automation_inventory_with_writable_roots_when_read(&project, std::slice::from_ref(&project)).unwrap();
        let hooks_were_checked = configured.alias_targets.contains(&hooks_target.canonicalize().unwrap());
        let configured_was_checked = configured.alias_targets.contains(&metadata_targets[0]);
        eprintln!("intrinsic metadata excluded={intrinsic_was_excluded}, real-state hooks checked={hooks_were_checked}, configured shared target checked={configured_was_checked}");
        assert!(intrinsic_was_excluded && hooks_were_checked && configured_was_checked, "intrinsic origin classification lost its cost boundary or a program origin");
        eprintln!("measured three renamed intrinsic metadata destinations, linked-hook control and configured-origin override");
    }

    #[test]
    fn large_protected_metadata_directories_do_not_require_a_recursive_alias_census() {
        if let Some(reason) = crate::enforcement::scratch_short_of(536_870_912) {
            crate::enforcement::stood_down("large metadata directory preparation", Some(&reason), "this gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let (base, project, scratch) = marker_fixture();
        let owner = CloneInventoryFixture(base);
        let modules = project.join(".git/modules/library/objects/cache");
        std::fs::create_dir_all(&modules).unwrap();
        for index in 0..65_560 { std::fs::write(modules.join(format!("object-{index}")), b"").unwrap(); }
        let approved = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, false).unwrap();
        let root = std::path::PathBuf::from(approved.plan.newroot.to_str().unwrap()); drop(approved); super::cleanup(&root);
        let prepared = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true);
        let outcome = match prepared {
            Ok(tree) => {
                assert!(!tree.plan.project_read_only);
                let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap()); drop(tree); super::cleanup(&root);
                Ok(())
            }
            Err(why) => Err(why.to_string()),
        };
        drop(owner);
        eprintln!("measured metadata directory larger than the old census budget in {:?}: {outcome:?}", measured.elapsed());
        assert!(outcome.is_ok(), "ordinary protected metadata directory refused preparation: {outcome:?}");
    }

    #[test]
    fn a_configured_program_keeps_alias_protection_when_it_has_an_operational_git_name() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("configured operational-name alias protection", Some(&reason), "this gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let (base, project, scratch) = marker_fixture();
        let _owner = CloneInventoryFixture(base);
        let source = project.join(".git/objects/info/commit-graph");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, "program-bearing control").unwrap();
        let alias = project.join("configured-program-alias");
        std::fs::hard_link(&source, &alias).unwrap();
        std::fs::write(&alias, "visible-host-write").unwrap();
        assert_eq!(std::fs::read(&source).unwrap(), b"visible-host-write");
        assert!(marker_host_git(&project, &["config", "core.fsmonitor", source.to_str().unwrap()]).status.success());
        let mut outcomes = Vec::new();
        for protected in [false, true] {
            let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, protected).unwrap();
            let covered = tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((source, _, _), readonly)| source.to_str().unwrap() == alias.to_str().unwrap() && *readonly);
            outcomes.push((protected, covered));
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap()); drop(tree); super::cleanup(&root);
        }
        assert_eq!(outcomes, vec![(false, false), (true, true)], "the operational-name exclusion hid a configured program alias");
        eprintln!("measured configured program alias overriding its operational filename in {:?}", measured.elapsed());
    }

    #[test]
    fn a_wide_unrelated_build_directory_keeps_a_known_program_alias_readonly() {
        if let Some(reason) = crate::enforcement::scratch_short_of(536_870_912) {
            crate::enforcement::stood_down("wide build with a program alias", Some(&reason), "this gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let (base, project, scratch) = marker_fixture();
        let _owner = CloneInventoryFixture(base);
        let alias = project.join("config-alias");
        std::fs::hard_link(project.join(".git/config"), &alias).unwrap();
        let build = project.join("build-output");
        std::fs::create_dir(&build).unwrap();
        for index in 0..65_560 { std::fs::write(build.join(format!("artifact-{index}")), b"").unwrap(); }
        let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).expect("an unrelated large build directory refused a known program alias");
        assert!(tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((source, _, _), readonly)| source.to_str().unwrap() == alias.to_str().unwrap() && *readonly), "the large subtree hid an observable root-level program alias");
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap()); drop(tree); super::cleanup(&root);
        eprintln!("measured known root-level program alias protection beside a build larger than the census budget in {:?}", measured.elapsed());
    }

    #[test]
    fn absent_configuration_places_protect_dedicated_parents_for_every_selected_key() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("all configured absent parent bindings", Some(&reason), "this filtered library gate after the operator frees space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let parent = project.join("outer/guarded tools");
        std::fs::create_dir_all(&parent).unwrap();
        let alias = base.join("project-view");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        for (key, path_value) in crate::tools::paths::configured_place_keys_for_test() {
            std::fs::write(project.join(".git/config"), "[core]\nrepositoryformatversion = 0\n").unwrap();
            let target = parent.join("missing/child");
            let value = if path_value { target.display().to_string() } else { format!("'{}' --flag", target.display()) };
            let configured = marker_host_git(&project, &["config", "--local", &key, &value]);
            assert!(configured.status.success(), "{key}: {}", String::from_utf8_lossy(&configured.stderr));
            let prepare = |protected| super::ToolTree::prepared_for_with_access(&alias, &scratch, true, &[], None, false, protected);
            let approved = prepare(false).unwrap();
            assert!(approved.plan.automation.is_empty());
            let root = std::path::PathBuf::from(approved.plan.newroot.to_str().unwrap()); drop(approved); super::cleanup(&root);
            let tree = prepare(true).unwrap();
            assert!(!tree.plan.project_read_only, "ordinary output froze for {key}");
            assert!(tree.plan.automation.iter().any(|(source, _, _)| source.to_str().unwrap() == parent.to_str().unwrap()), "dedicated parent discarded for {key}");
            assert!(!target.exists(), "preparation created host configuration for {key}");
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap()); drop(tree); super::cleanup(&root);
        }
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn absent_configuration_at_a_writable_root_has_an_actionable_refusal() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("absent root configuration refusal", Some(&reason), "this filtered library gate after the operator frees space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let configured = marker_host_git(&project, &["config", "core.hooksPath", "missing-hooks"]);
        assert!(configured.status.success());
        let approved = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, false).unwrap();
        let root = std::path::PathBuf::from(approved.plan.newroot.to_str().unwrap()); drop(approved); super::cleanup(&root);
        let error = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).err().expect("missing root configuration remained creatable").to_string();
        assert!(error.contains("missing-hooks") && error.contains("operator") && error.contains("dedicated"), "{error}");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn an_absent_configuration_created_after_capture_refuses_preparation() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("absent configuration capture race", Some(&reason), "this filtered library gate after the operator frees space");
            return;
        }
        for symlink in [false, true] {
            let (base, project, scratch) = marker_fixture();
            std::fs::create_dir(project.join("guarded")).unwrap();
            assert!(marker_host_git(&project, &["config", "core.hooksPath", "guarded/missing"]).status.success());
            let target = project.join("guarded/missing");
            super::BEFORE_AUTOMATION_OPEN.with(|held| *held.borrow_mut() = Some(Box::new(move || {
                if symlink { std::os::unix::fs::symlink("elsewhere", &target).unwrap(); }
                else { std::fs::write(&target, "appeared").unwrap(); }
            })));
            let error = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).err().expect("configuration appearance was accepted").to_string();
            assert!(error.contains("operator"), "{error}");
            std::fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn absent_configuration_parent_replacement_and_nondirectory_components_refuse() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("absent configuration identity and type controls", Some(&reason), "this filtered library gate after the operator frees space");
            return;
        }
        for replaced in [false, true] {
            let (base, project, scratch) = marker_fixture();
            if replaced {
                std::fs::create_dir(project.join("guarded")).unwrap();
                let original = project.join("guarded");
                let retained = project.join("retained");
                super::BEFORE_AUTOMATION_OPEN.with(|held| *held.borrow_mut() = Some(Box::new(move || {
                    std::fs::rename(&original, &retained).unwrap();
                    std::fs::create_dir(&original).unwrap();
                })));
            } else { std::fs::write(project.join("guarded"), "not a directory").unwrap(); }
            assert!(marker_host_git(&project, &["config", "core.hooksPath", "guarded/missing"]).status.success());
            let error = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).err().expect("changed or nondirectory configuration topology was accepted").to_string();
            assert!(error.contains("operator"), "{error}");
            std::fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn absent_configuration_distinguishes_writable_and_readonly_grant_roots() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("absent configuration grant root controls", Some(&reason), "this filtered library gate after the operator frees space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        std::fs::create_dir(project.join("guarded")).unwrap();
        assert!(marker_host_git(&project, &["config", "core.hooksPath", "guarded/missing"]).status.success());
        let grant = super::Mount { source: project.join("guarded"), access: super::Access::ReadWrite, approved_roots: Vec::new() };
        let approved = super::ToolTree::prepared_for_with_access(&project, &scratch, true, std::slice::from_ref(&grant), None, false, false).unwrap();
        let root = std::path::PathBuf::from(approved.plan.newroot.to_str().unwrap()); drop(approved); super::cleanup(&root);
        let error = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[grant], None, false, true).err().expect("writable grant root was silently frozen").to_string();
        assert!(error.contains("operator") && error.contains("grant root"), "{error}");
        std::fs::create_dir(project.join("sub")).unwrap();
        assert!(marker_host_git(&project, &["config", "core.hooksPath", "missing-at-parent"]).status.success());
        let readonly = super::Mount { source: project.clone(), access: super::Access::ReadOnly, approved_roots: Vec::new() };
        let tree = super::ToolTree::prepared_for_with_access(&project.join("sub"), &scratch, true, &[readonly], None, false, true).expect("an already readonly ancestor needs no writable-root refusal");
        assert!(!tree.plan.project_read_only, "nested ordinary project output froze");
        assert!(!tree.plan.automation.iter().any(|(source, _, _)| source.to_str().unwrap() == project.to_str().unwrap()), "readonly ancestor overlay would recursively freeze the nested project");
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap()); drop(tree); super::cleanup(&root);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn absent_configuration_parents_cover_declared_aliases_and_descendants() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("absent configuration visible grant views", Some(&reason), "this filtered library gate after the operator frees space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let parent = project.join("outer/guarded");
        std::fs::create_dir_all(parent.join("sibling")).unwrap();
        assert!(marker_host_git(&project, &["config", "core.hooksPath", "outer/guarded/missing"]).status.success());
        let alias = base.join("linked-project");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        for grant in [project.join("outer"), parent.join("sibling")] {
            let declared = [super::Mount { source: grant.clone(), access: super::Access::ReadWrite, approved_roots: Vec::new() }];
            let tree = super::ToolTree::prepared_for_with_access(&alias, &scratch, true, &declared, None, false, true).unwrap();
            assert!(tree.plan.binds.iter().any(|(source, _, readonly, _)| source.to_str().unwrap() == grant.to_str().unwrap() && !readonly), "writable grant control absent");
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            let canonical_source = if grant.starts_with(&parent) { grant.clone() } else { parent.clone() };
            let canonical_target = root.join(canonical_source.strip_prefix("/").unwrap());
            let alias_target = root.join(alias.strip_prefix("/").unwrap()).join("outer/guarded");
            assert!(tree.plan.automation.iter().any(|(source, target, _)| source.to_str().unwrap() == canonical_source.to_str().unwrap() && target.to_str().unwrap() == canonical_target.to_str().unwrap()), "canonical intersection lacked readonly protection");
            assert!(tree.plan.automation.iter().any(|(source, target, _)| source.to_str().unwrap() == parent.to_str().unwrap() && target.to_str().unwrap() == alias_target.to_str().unwrap()), "primary alias parent lacked readonly protection");
            drop(tree); super::cleanup(&root);
        }
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn absent_configuration_outside_the_nested_project_protects_writable_temp_views() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("absent configuration temp view stages", Some(&reason), "this filtered library gate after the operator frees space");
            return;
        }
        let (base, project, _) = marker_fixture();
        let cwd = project.join("sub");
        let scratch = project.join("scratch");
        let parent = scratch.join("tmp/guarded");
        std::fs::create_dir(&cwd).unwrap();
        std::fs::create_dir_all(&parent).unwrap();
        assert!(marker_host_git(&project, &["config", "core.hooksPath", "scratch/tmp/guarded/missing"]).status.success());
        for evidence in [false, true] {
            let tree = super::ToolTree::prepared_for_with_access(&cwd, &scratch, true, &[], None, evidence, true).unwrap();
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            let target = root.join(if evidence { "run/resolute-tmp/guarded" } else { "tmp/guarded" });
            let expected_stage = if evidence { tree.plan.binds.len() + 2 } else { 0 };
            assert!(tree.plan.automation.iter().zip(&tree.plan.automation_stages).any(|((source, bound, _), stage)| source.to_str().unwrap() == parent.to_str().unwrap() && bound.to_str().unwrap() == target.to_str().unwrap() && *stage == expected_stage), "writable temp exposure outside the nested project missed its stage: evidence={evidence}");
            drop(tree); super::cleanup(&root);
        }
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn namespace_absent_configuration_appearance_after_preparation_refuses_exec() {
        use std::os::unix::process::CommandExt;
        if !git_marker_runtime_available() { return; }
        let (base, project, scratch) = marker_fixture();
        std::fs::create_dir(project.join("guarded")).unwrap();
        assert!(marker_host_git(&project, &["config", "core.hooksPath", "guarded/missing"]).status.success());
        let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        std::fs::write(project.join("guarded/missing"), "appeared").unwrap();
        let mut child = std::process::Command::new("/bin/true");
        child.current_dir(&project);
        // SAFETY: the prepared owned tree applies namespace operations before exec.
        unsafe { child.pre_exec(move || tree.enter_here()); }
        let refused = match child.spawn() { Err(_) => true, Ok(mut child) => { let _ = child.wait(); false } };
        super::cleanup(&root);
        std::fs::remove_dir_all(base).unwrap();
        assert!(refused, "configuration appeared after preparation but exec still started");
    }

    #[test]
    fn namespace_absent_configuration_cannot_be_planted_or_moved_for_host_git() {
        use std::os::unix::fs::PermissionsExt;
        if !git_marker_runtime_available() { return; }
        for protected in [false, true] {
            let (base, project, scratch) = marker_fixture();
            let parent = project.join("outer/guarded");
            std::fs::create_dir_all(&parent).unwrap();
            let helper = project.join("monitor");
            let witness = project.join("helper-ran");
            std::fs::write(&helper, format!("#!/bin/sh\nprintf observed > {}\nprintf 'token\\0'\n", crate::cli::shell_quote(witness.to_str().unwrap()))).unwrap();
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert!(marker_host_git(&project, &["config", "include.path", "../outer/guarded/missing.inc"]).status.success());
            let payload = format!("[core]\nfsmonitor = {}\n", helper.display());
            let plant = format!("printf %s {} > outer/guarded/missing.inc", crate::cli::shell_quote(&payload));
            let command = if protected { format!("printf ordinary > ordinary-output; if {plant}; then exit 63; fi; if mv outer moved; then exit 64; fi") }
                else { format!("set -e; printf ordinary > ordinary-output; {plant}") };
            let alias = base.join("linked-project");
            std::os::unix::fs::symlink(&project, &alias).unwrap();
            let output = marker_tree_run(&alias, &scratch, protected, &[], &command);
            assert!(output.status.success(), "protected={protected}: {}", String::from_utf8_lossy(&output.stderr));
            assert_eq!(std::fs::read(project.join("ordinary-output")).unwrap(), b"ordinary");
            assert!(marker_host_git(&project, &["status", "--porcelain"]).status.success());
            assert_eq!(witness.exists(), !protected, "host Git witness disagreed with the planted include control");
            assert_eq!(parent.join("missing.inc").exists(), !protected);
            std::fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn absent_external_configuration_protects_only_its_granted_parent() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("absent external configuration parent binding", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let (base, project, scratch) = marker_fixture();
        let outer = base.join("external-tools");
        let parent = outer.join("guarded");
        let missing = parent.join("missing-hooks");
        std::fs::create_dir_all(&parent).unwrap();
        std::fs::write(outer.join("ordinary"), "ordinary-control").unwrap();
        assert!(marker_host_git(&project, &["config", "core.hooksPath", missing.to_str().unwrap()]).status.success());
        let grant = super::Mount { source: outer.clone(), access: super::Access::ReadWrite, approved_roots: Vec::new() };
        let mut outcomes = Vec::new();
        for protected in [false, true] {
            let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, std::slice::from_ref(&grant), None, false, protected).unwrap();
            let stage = tree.plan.binds.iter().position(|(source, _, readonly, _)| source.to_str().unwrap() == outer.to_str().unwrap() && !readonly).expect("writable external grant control missing") + 1;
            let covered = tree.plan.automation.iter().zip(&tree.plan.automation_stages).zip(&tree.plan.automation_read_only).any(|(((source, _, _), at), readonly)| source.to_str().unwrap() == parent.to_str().unwrap() && *at == stage && *readonly);
            let widened = tree.plan.automation.iter().any(|(source, _, _)| source.to_str().unwrap() == outer.to_str().unwrap());
            assert!(!tree.plan.project_read_only && !widened, "protecting a missing external target froze the ordinary project or widened to its granted ancestor");
            outcomes.push((protected, covered));
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            drop(tree); super::cleanup(&root);
        }
        assert!(!missing.exists() && std::fs::read(outer.join("ordinary")).unwrap() == b"ordinary-control");
        std::fs::remove_dir_all(base).unwrap();
        assert_eq!(outcomes, vec![(false, false), (true, true)], "an explicitly granted external missing hook target lost its parent boundary");
        eprintln!("measured external missing hook parent binding, exact grant stage, ordinary and approved controls in {:?}", measured.elapsed());
    }

    #[test]
    fn absent_configuration_outside_the_repository_protects_writable_temp_views() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("absent configuration external temp stages", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let (base, project, scratch) = marker_fixture();
        let parent = scratch.join("tmp/guarded");
        let missing = parent.join("missing-hooks");
        std::fs::create_dir_all(&parent).unwrap();
        assert!(marker_host_git(&project, &["config", "core.hooksPath", missing.to_str().unwrap()]).status.success());
        let mut outcomes = Vec::new();
        for evidence in [false, true] {
            let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, evidence, true).unwrap();
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            let target = root.join(if evidence { "run/resolute-tmp/guarded" } else { "tmp/guarded" });
            let expected_stage = if evidence { tree.plan.binds.len() + 2 } else { 0 };
            let covered = tree.plan.automation.iter().zip(&tree.plan.automation_stages).zip(&tree.plan.automation_read_only).any(|(((source, bound, _), stage), readonly)| source.to_str().unwrap() == parent.to_str().unwrap() && bound.to_str().unwrap() == target.to_str().unwrap() && *stage == expected_stage && *readonly);
            assert!(!tree.plan.project_read_only || evidence, "ordinary project writes froze");
            outcomes.push((evidence, covered));
            drop(tree); super::cleanup(&root);
        }
        assert!(!missing.exists());
        std::fs::remove_dir_all(base).unwrap();
        assert_eq!(outcomes, vec![(false, true), (true, true)], "missing config outside the worktree lost its actual writable temp exposure");
        eprintln!("measured absent external scratch configuration in ordinary and Evidence temp views in {:?}", measured.elapsed());
    }

    #[test]
    fn readonly_absent_configuration_ignores_unwritable_nondirectory_targets() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("readonly missing configuration compatibility", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let (base, project, scratch) = marker_fixture();
        let nested = project.join("nested");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(project.join("not-a-directory"), "ordinary-control").unwrap();
        assert!(marker_host_git(&project, &["config", "core.hooksPath", "not-a-directory/missing"]).status.success());
        assert!(marker_host_git(&project, &["config", "--get", "core.hooksPath"]).status.success(), "the Git configuration read control failed");
        let readonly = super::Mount { source: project.clone(), access: super::Access::ReadOnly, approved_roots: Vec::new() };
        for (cwd, declarations, evidence) in [(&project, Vec::new(), true), (&nested, vec![readonly], false)] {
            let tree = super::ToolTree::prepared_for_with_access(cwd, &scratch, true, &declarations, None, evidence, true).expect("an irrelevant unwritable target broke readonly preparation");
            assert_eq!(tree.plan.project_read_only, evidence);
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            drop(tree); super::cleanup(&root);
        }
        std::fs::remove_dir_all(base).unwrap();
        eprintln!("measured readonly project and borrowed readonly ancestor compatibility for irrelevant nondirectory configuration in {:?}", measured.elapsed());
    }

    #[test]
    fn namespace_absent_configuration_external_grants_and_temp_keep_host_git_clean() {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::process::CommandExt;
        if !git_marker_runtime_available() { return; }
        let measured = std::time::Instant::now();
        for exposure in ["grant", "temporary", "evidence"] {
            for protected in [false, true] {
                let (base, project, scratch) = marker_fixture();
                let external = base.join("external");
                let evidence = exposure == "evidence";
                let source_root = if exposure == "grant" { external.clone() } else { scratch.join("tmp") };
                let namespace_root = match exposure { "grant" => external.clone(), "temporary" => std::path::PathBuf::from("/tmp"), _ => std::path::PathBuf::from("/run/resolute-tmp") };
                let parent = source_root.join("outer/guarded");
                let missing = parent.join("missing.inc");
                std::fs::create_dir_all(&parent).unwrap();
                let helper = project.join("monitor");
                let witness = project.join("helper-ran");
                std::fs::write(&helper, format!("#!/bin/sh\nprintf observed > {}\nprintf 'token\\0'\n", crate::cli::shell_quote(witness.to_str().unwrap()))).unwrap();
                std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
                assert!(marker_host_git(&project, &["config", "include.path", missing.to_str().unwrap()]).status.success());
                assert!(marker_host_git(&project, &["status", "--porcelain"]).status.success() && !witness.exists(), "the absent include control executed a helper");
                let declared = if exposure == "grant" { vec![super::Mount { source:external, access:super::Access::ReadWrite, approved_roots:Vec::new() }] } else { Vec::new() };
                let payload = format!("[core]\nfsmonitor = {}\n", crate::cli::shell_quote(helper.to_str().unwrap()));
                let destination = namespace_root.join("outer/guarded/missing.inc");
                let ordinary = if evidence { namespace_root.join("ordinary-output") } else { project.join("ordinary-output") };
                let plant = format!("printf %s {} > {}", crate::cli::shell_quote(&payload), crate::cli::shell_quote(destination.to_str().unwrap()));
                let mut text = format!("set -e; printf ordinary > {}; ", crate::cli::shell_quote(ordinary.to_str().unwrap()));
                if protected {
                    text.push_str(&format!("if {plant}; then exit 63; fi; if mv {} {}; then exit 64; fi", crate::cli::shell_quote(namespace_root.join("outer").to_str().unwrap()), crate::cli::shell_quote(namespace_root.join("moved").to_str().unwrap())));
                } else { text.push_str(&plant); }
                let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &declared, None, evidence, protected).unwrap();
                let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
                let mut child = std::process::Command::new("/bin/sh");
                child.args(["-c", &text]).current_dir(&project);
                // SAFETY: the owned prepared tree applies namespace syscalls before exec.
                unsafe { child.pre_exec(move || tree.enter_here()); }
                let output = marker_bounded_output(&mut child);
                super::cleanup(&root);
                assert!(output.status.success(), "{exposure} protected={protected}: {}", String::from_utf8_lossy(&output.stderr));
                let ordinary_source = if evidence { source_root.join("ordinary-output") } else { project.join("ordinary-output") };
                assert_eq!(std::fs::read(ordinary_source).unwrap(), b"ordinary");
                assert!(marker_host_git(&project, &["status", "--porcelain"]).status.success());
                assert_eq!(witness.exists(), !protected, "host Git helper control disagreed: {exposure} protected={protected}");
                assert_eq!(missing.exists(), !protected, "missing include changed: {exposure} protected={protected}");
                std::fs::remove_dir_all(base).unwrap();
            }
        }
        eprintln!("measured external grant, ordinary temp and Evidence temp missing includes, ancestor moves and actual host Git helper controls in {:?}", measured.elapsed());
    }

    #[test]
    fn writable_configuration_redirects_refuse_before_and_after_targets_appear() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("missing configuration link routes", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        for external in [false, true] {
            for include in [false, true] {
                let (base, project, scratch) = marker_fixture();
                let _owner = CloneInventoryFixture(base.clone());
                let guarded = if external { base.join("guarded") } else { project.join("guarded") };
                std::fs::create_dir(&guarded).unwrap();
                std::fs::create_dir(project.join("nested")).unwrap();
                std::os::unix::fs::symlink(&guarded, project.join("redirect")).unwrap();
                let value = if include { "../redirect/missing" } else { "redirect/missing" };
                let key = if include { "include.path" } else { "core.hooksPath" };
                assert!(marker_host_git(&project, &["config", key, value]).status.success());
                let release = |tree: super::ToolTree| {
                    let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
                    drop(tree); super::cleanup(&root);
                };
                release(super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, false).expect("approved missing-link control failed"));
                let error = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).err().expect("a writable missing configuration link could be retargeted after preparation").to_string();
                assert!(error.contains("operator") && error.contains("configuration"), "{error}");
                release(super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, true, true).expect("a readonly project route must remain usable"));
                let declared = super::Mount { source: project.clone(), access: super::Access::ReadOnly, approved_roots: Vec::new() };
                release(super::ToolTree::prepared_for_with_access(&project.join("nested"), &scratch, true, &[declared], None, false, true).expect("a borrowed readonly route must remain usable"));
                if include { std::fs::write(guarded.join("missing"), "[fixture]\nvalue = control\n").unwrap(); }
                else { std::fs::create_dir(guarded.join("missing")).unwrap(); }
                let error = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).err().expect("an existing writable configuration redirect remained replaceable").to_string();
                assert!(error.contains("operator") && error.contains("redirect"), "{error}");
                release(super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, false).expect("approved existing-link control failed"));
                release(super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, true, true).expect("an existing readonly configuration route must remain usable"));
            }
        }
        eprintln!("measured writable link refusal before and after target creation with internal, external, include-origin, approved and readonly controls in {:?}", measured.elapsed());
    }

    #[test]
    fn absent_configuration_external_link_chains_cannot_hide_a_writable_middle_redirect() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("missing configuration chained link routes", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        for relative in [false, true] {
            let (base, project, scratch) = marker_fixture();
            let _owner = CloneInventoryFixture(base.clone());
            let outside = base.join("outside");
            let guarded = project.join("guarded");
            std::fs::create_dir(&outside).unwrap();
            std::fs::create_dir(&guarded).unwrap();
            std::os::unix::fs::symlink("guarded", project.join("redirect")).unwrap();
            std::os::unix::fs::symlink(if relative { std::path::PathBuf::from("../project/redirect") } else { project.join("redirect") }, outside.join("second")).unwrap();
            std::os::unix::fs::symlink("second", outside.join("first")).unwrap();
            let missing = outside.join("first/missing");
            assert!(marker_host_git(&project, &["config", "core.hooksPath", missing.to_str().unwrap()]).status.success());
            let release = |tree: super::ToolTree| {
                let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
                drop(tree); super::cleanup(&root);
            };
            release(super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, false).expect("approved external-chain control failed"));
            let error = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).err().expect("immutable external links hid a writable intermediate redirect").to_string();
            assert!(error.contains("operator") && error.contains("configuration"), "{error}");
            std::fs::remove_file(outside.join("second")).unwrap();
            std::os::unix::fs::symlink(&guarded, outside.join("second")).unwrap();
            let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).expect("readonly external aliases to a protected canonical parent must remain usable");
            assert!(tree.plan.automation.iter().any(|(source, _, _)| source.to_str().unwrap() == guarded.to_str().unwrap()), "the canonical writable parent lost its readonly overlay");
            release(tree);
        }
        eprintln!("measured three-hop external-to-writable missing routes, relative targets, approved and readonly-alias controls in {:?}", measured.elapsed());
    }

    #[test]
    fn a_bounded_configuration_failure_cannot_drop_writable_evidence_temp_protection() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("bounded Evidence configuration routes", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let (base, project, scratch) = marker_fixture();
        let _owner = CloneInventoryFixture(base.clone());
        let missing = scratch.join("tmp").join(std::iter::repeat_n("level", 70).collect::<std::path::PathBuf>()).join("missing-hooks");
        assert!(marker_host_git(&project, &["config", "core.hooksPath", missing.to_str().unwrap()]).status.success());
        let approved = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, true, false).expect("approved bounded-route control failed");
        let root = std::path::PathBuf::from(approved.plan.newroot.to_str().unwrap());
        drop(approved); super::cleanup(&root);
        let error = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, true, true).err().expect("a bounded discovery failure discarded writable Evidence temp configuration").to_string();
        assert!(error.contains("operator") && error.contains("configuration"), "{error}");
        assert!(!missing.exists());
        eprintln!("measured bounded missing configuration failure under writable Evidence temp with approved control in {:?}", measured.elapsed());
    }

    #[test]
    fn unresolved_external_configuration_graphs_cannot_discard_a_writable_middle_link() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("unresolved configuration link graphs", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let (base, project, scratch) = marker_fixture();
        let _owner = CloneInventoryFixture(base.clone());
        let outside = base.join("outside");
        let guarded = project.join("guarded");
        std::fs::create_dir(&outside).unwrap();
        std::fs::create_dir_all(guarded.join("hooks")).unwrap();
        std::os::unix::fs::symlink(project.join("redirect"), outside.join("first")).unwrap();
        std::os::unix::fs::symlink(outside.join("first"), project.join("redirect")).unwrap();
        let route = outside.join("first/missing");
        assert!(marker_host_git(&project, &["config", "core.hooksPath", route.to_str().unwrap()]).status.success());
        let release = |tree: super::ToolTree| {
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            drop(tree); super::cleanup(&root);
        };
        for evidence in [false, true] {
            release(super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, evidence, false).expect("approved unresolved-route control failed"));
            let error = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, evidence, true).err().expect("an unresolved external graph hid its writable middle link").to_string();
            assert!(error.contains("operator") && error.contains("configuration"), "{error}");
        }
        std::fs::remove_file(outside.join("first")).unwrap();
        std::os::unix::fs::symlink(&guarded, outside.join("first")).unwrap();
        assert!(marker_host_git(&project, &["config", "core.hooksPath", outside.join("first/hooks").to_str().unwrap()]).status.success());
        release(super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).expect("a valid readonly existing route must remain usable"));
        eprintln!("measured cyclic external graph refusal before ordinary and Evidence execution with approved and valid readonly-existing controls in {:?}", measured.elapsed());
    }

    #[test]
    fn configured_parent_steps_keep_pinned_and_nonwritable_routes_available() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("configured parent route controls", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let _owner = CloneInventoryFixture(base.clone());
        let parent = project.join("protected-parent");
        let hooks = parent.join("hooks");
        let outside = base.join("readonly");
        for directory in [&hooks, &outside.join("tools"), &outside.join("hooks")] { std::fs::create_dir_all(directory).unwrap(); }
        let routes = [
            parent.join("../protected-parent/hooks"),
            project.join(".git/../protected-parent/hooks"),
            project.join("../project/protected-parent/hooks"),
            outside.join("tools/../hooks"),
        ];
        let readonly = super::Mount { source: outside.clone(), access: super::Access::ReadOnly, approved_roots: Vec::new() };
        for route in routes {
            assert!(marker_host_git(&project, &["config", "core.hooksPath", route.to_str().unwrap()]).status.success());
            let grants = if route.starts_with(&outside) { std::slice::from_ref(&readonly) } else { &[] };
            let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, grants, None, false, true).unwrap();
            assert!(!tree.plan.project_read_only, "a safe parent-step route froze ordinary project writes");
            assert!(!tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((source, _, _), readonly)| *readonly && std::path::Path::new(source.to_str().unwrap()) == project), "a safe parent-step route added a readonly project overlay");
            std::fs::write(project.join("ordinary-output"), b"ordinary").unwrap();
            assert_eq!(std::fs::read(project.join("ordinary-output")).unwrap(), b"ordinary");
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            drop(tree); super::cleanup(&root);
        }
        eprintln!("measured protected-parent, intrinsic Git-parent, grant-root and nonwritable parent-step controls with ordinary project writes");
    }

    #[test]
    fn configured_parent_steps_require_a_pinned_popped_directory() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("configured parent route", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let _owner = CloneInventoryFixture(base.clone());
        let popped = project.join("tools");
        let protected = project.join("protected-hooks");
        let alternate = base.join("alternate");
        for path in [&popped, &protected, &alternate.join("child"), &alternate.join("protected-hooks")] { std::fs::create_dir_all(path).unwrap(); }
        std::fs::write(protected.join("value"), b"planned").unwrap();
        std::fs::write(alternate.join("protected-hooks/value"), b"changed").unwrap();
        let route = popped.join("../protected-hooks");
        assert_eq!(std::fs::read(route.join("value")).unwrap(), b"planned");
        assert!(marker_host_git(&project, &["config", "core.hooksPath", route.to_str().unwrap()]).status.success());
        let control = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, false).unwrap();
        let root = std::path::PathBuf::from(control.plan.newroot.to_str().unwrap());
        drop(control); super::cleanup(&root);
        let planned = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true);
        let protected_or_refused = match planned {
            Err(_) => true,
            Ok(tree) => {
                let covered = tree.plan.project_read_only
                    || tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((source, _, _), readonly)| *readonly && popped.starts_with(std::path::Path::new(source.to_str().unwrap())))
                    || tree.plan.absent_ancestors.iter().any(|(source, _, _, _)| std::path::Path::new(source.to_str().unwrap()) == popped);
                let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
                drop(tree); super::cleanup(&root);
                covered
            }
        };
        std::fs::rename(&popped, project.join("retained-tools")).unwrap();
        std::os::unix::fs::symlink(alternate.join("child"), &popped).unwrap();
        assert_eq!(std::fs::read(route.join("value")).unwrap(), b"changed");
        assert_eq!(std::fs::read(protected.join("value")).unwrap(), b"planned");
        assert!(protected_or_refused, "an unpinned popped directory can redirect the configured kernel route after planning");
        eprintln!("measured configured parent route planning and an actual kernel redirect after sibling replacement");
    }

    fn marker_fixture() -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        let base = crate::storage::scratch::root().join(format!("marker-runtime-{}", crate::session::live::new_id()));
        let project = base.join("project");
        let scratch = base.join("scratch");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&scratch).unwrap();
        let init = marker_host_git(&project, &["init", "-q"]);
        assert!(init.status.success(), "the operator installs Git before measuring marker rows: {}", String::from_utf8_lossy(&init.stderr));
        (base, project, scratch)
    }

    #[test]
    fn namespace_git_marker_directory_cannot_be_renamed_and_replaced() {
        if !git_marker_runtime_available() { return; }
        let started = std::time::Instant::now();
        let mut measured = Vec::new();
        for protected in [false, true] {
            let (base, project, scratch) = marker_fixture();
            let original = std::fs::read(project.join(".git/config")).unwrap();
            let output = marker_tree_run(&project, &scratch, protected, &[], "if mv .git retained; then mkdir .git && printf replacement > .git/config; fi");
            let replaced = std::fs::read(project.join(".git/config")).unwrap_or_default();
            let retained = project.join("retained").exists();
            measured.push((protected, output.status, retained, replaced.clone()));
            std::fs::remove_dir_all(base).unwrap();
            if protected {
                assert!(!retained && replaced == original, "directory marker moved despite protection: {measured:?}");
            } else {
                assert!(retained && replaced == b"replacement", "unprotected rename/replacement control was not observable: {measured:?}");
            }
        }
        eprintln!("measured real user-namespace directory marker rename/replacement in {:?}: {measured:?}", started.elapsed());
    }

    #[test]
    fn namespace_linked_git_marker_cannot_be_rewritten_or_renamed() {
        if !git_marker_runtime_available() { return; }
        let started = std::time::Instant::now();
        for protected in [false, true] {
            for rename in [false, true] {
                let (base, project, scratch) = marker_fixture();
                let seed = marker_tree_run(&project, &scratch, false, &[], "printf ordinary > tracked && git add tracked && git -c user.name=fixture -c user.email=fixture@fixture.invalid -c commit.gpgsign=false -c core.hooksPath=/dev/null commit -qm seed");
                assert!(seed.status.success(), "linked-worktree seed failed: {}", String::from_utf8_lossy(&seed.stderr));
                let linked = project.join("checkout");
                let added = marker_host_git(&project, &["worktree", "add", "-q", "-b", "linked", linked.to_str().unwrap()]);
                assert!(added.status.success(), "linked-worktree control failed: {}", String::from_utf8_lossy(&added.stderr));
                let original = std::fs::read(linked.join(".git")).unwrap();
                let declared = [super::Mount { approved_roots: Vec::new(), source: project.join(".git"), access: super::Access::ReadWrite }];
                let command = if rename { "if mv .git retained; then printf replacement > .git; fi" } else { "printf replacement > .git" };
                let output = marker_tree_run(&linked, &scratch, protected, &declared, command);
                let bytes = std::fs::read(linked.join(".git")).unwrap_or_default();
                let retained = linked.join("retained").exists();
                std::fs::remove_dir_all(base).unwrap();
                if protected {
                    assert!(bytes == original && !retained, "linked marker changed: rename={rename}, status={}, stderr={}", output.status, String::from_utf8_lossy(&output.stderr));
                } else {
                    assert_eq!(bytes, b"replacement", "unprotected linked marker control failed: rename={rename}, stderr={}", String::from_utf8_lossy(&output.stderr));
                    assert_eq!(retained, rename);
                }
                eprintln!("measured linked marker: protected={protected}, rename={rename}, status={}", output.status);
            }
        }
        eprintln!("measured linked user-namespace marker rows in {:?}", started.elapsed());
    }

    #[test]
    fn namespace_git_marker_preserves_index_commit_and_object_writes() {
        if !git_marker_runtime_available() { return; }
        let (base, project, scratch) = marker_fixture();
        let original = std::fs::read(project.join(".git/config")).unwrap();
        let output = marker_tree_run(&project, &scratch, true, &[], "set -e; printf ordinary > tracked; git add tracked; git -c user.name=fixture -c user.email=fixture@fixture.invalid -c commit.gpgsign=false -c core.hooksPath=/dev/null commit -qm seed; printf object-control | git hash-object -w --stdin; if printf changed > .git/config; then exit 63; fi; git status --porcelain; git rev-parse --verify HEAD");
        let unchanged = std::fs::read(project.join(".git/config")).unwrap() == original;
        let committed = marker_host_git(&project, &["show", "HEAD:tracked"]);
        std::fs::remove_dir_all(base).unwrap();
        eprintln!("measured ordinary writes, index, commit, objects and existing config refusal: status={}, stdout={}, stderr={}", output.status, String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success() && unchanged);
        assert!(committed.status.success());
        assert_eq!(committed.stdout, b"ordinary");
    }

    #[test]
    fn namespace_git_marker_bind_cannot_be_unmounted() {
        if !git_marker_runtime_available() { return; }
        for file_marker in [false, true] {
            let (base, project, scratch) = marker_fixture();
            if file_marker {
                std::fs::rename(project.join(".git"), project.join("metadata")).unwrap();
                std::fs::write(project.join(".git"), "gitdir: metadata\n").unwrap();
            }
            let output = marker_tree_run(&project, &scratch, true, &[], "/usr/bin/python3 -c 'import ctypes,errno,os; target=os.path.join(os.getcwd(),\".git\"); mounts=[line.split()[4] for line in open(\"/proc/self/mountinfo\")]; assert target in mounts, (target,mounts); c=ctypes.CDLL(None,use_errno=True); result=c.umount2(b\".git\",2); problem=ctypes.get_errno(); print(result,problem); assert result == -1 and problem == errno.EPERM'");
            std::fs::remove_dir_all(base).unwrap();
            eprintln!("measured distinct marker mount and umount2 denial: file_marker={file_marker}, status={}, stdout={}, stderr={}", output.status, String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            assert!(output.status.success(), "the operator inspects mount/capability enforcement and installs /usr/bin/python3 in the ledger image before measuring this row");
        }
    }

    #[test]
    fn a_git_marker_file_with_another_hardlink_keeps_readonly_alias_protection() {
        use std::os::unix::fs::MetadataExt;
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("Git file marker alias preparation", Some(&reason), "this row after the operator frees scratch space");
            return;
        }
        let started = std::time::Instant::now();
        let (base, project, scratch) = marker_fixture();
        std::fs::rename(project.join(".git"), project.join("metadata")).unwrap();
        let marker = project.join(".git");
        std::fs::write(&marker, "gitdir: metadata\n").unwrap();
        let prepare = |protected| {
            let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, protected)?;
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            drop(tree);
            super::cleanup(&root);
            Ok::<(), std::io::Error>(())
        };
        assert_eq!(std::fs::metadata(&marker).unwrap().nlink(), 1);
        prepare(true).expect("a single-link marker must retain protected preparation");
        std::fs::hard_link(&marker, project.join("marker-alias")).unwrap();
        assert_eq!(std::fs::metadata(&marker).unwrap().nlink(), 2);
        prepare(false).expect("operator-approved marker preparation must retain its exemption");
        let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).expect("hardlinked marker must retain protected preparation");
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        let target = root.join(project.strip_prefix("/").unwrap()).join("marker-alias");
        let alias_readonly = tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((source, bound, _), readonly)| source.to_str().unwrap() == project.join("marker-alias").to_str().unwrap() && bound.to_str().unwrap() == target.to_str().unwrap() && *readonly);
        drop(tree); super::cleanup(&root);
        let retained = std::fs::read(project.join("marker-alias")).unwrap();
        std::fs::remove_dir_all(base).unwrap();
        eprintln!("measured compatible protected hardlinked marker with single-link and approved controls in {:?}", started.elapsed());
        assert_eq!(retained, b"gitdir: metadata\n");
        assert!(alias_readonly, "marker sibling alias has no readonly overlay");
    }

    #[test]
    fn namespace_git_marker_binding_keeps_a_borrowed_repository_readonly() {
        if !git_marker_runtime_available() { return; }
        let started = std::time::Instant::now();
        let (base, project, scratch) = marker_fixture();
        let nested = project.join("nested");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(project.join("outside-control"), "retained").unwrap();
        let declared = crate::tools::paths::the_enclosing_repository(&nested);
        assert!(declared.iter().any(|mount| mount.source == project.join(".git") && mount.access == super::Access::ReadOnly));
        assert!(declared.iter().any(|mount| mount.source == project && mount.access == super::Access::ReadOnly));
        let mut outcomes = Vec::new();
        for protected in [false, true] {
            let output = marker_tree_run(&nested, &scratch, protected, &declared, "set -e; printf ordinary > local-output; test \"$(cat local-output)\" = ordinary; git status --porcelain; if printf changed > ../outside-control; then exit 61; fi; if printf changed > ../.git/index-control; then exit 62; fi; if mkdir ../.git/object-control; then exit 63; fi; if mv ../.git ../retained-marker; then exit 64; fi");
            outcomes.push((protected, output.status, String::from_utf8_lossy(&output.stdout).into_owned(), String::from_utf8_lossy(&output.stderr).into_owned()));
        }
        let unchanged = std::fs::read(project.join("outside-control")).unwrap() == b"retained";
        let blocked = !project.join(".git/index-control").exists() && !project.join(".git/object-control").exists() && !project.join("retained-marker").exists();
        let local = std::fs::read(nested.join("local-output")).unwrap();
        std::fs::remove_dir_all(base).unwrap();
        eprintln!("measured borrowed repository readonly and writable nested project in {:?}: {outcomes:?}", started.elapsed());
        assert!(unchanged && blocked && local == b"ordinary" && outcomes.iter().all(|(_, status, _, _)| status.success()), "a marker self-bind reopened the borrowed ancestor or broke the nested project control: {outcomes:?}");
    }

    #[test]
    fn runtime_configuration_refusal_keeps_the_actual_cause_first() {
        let message = super::unread_repository_config(&crate::tools::paths::ConfigUnread::UnsafeRoute("HOME is unset".to_string()));
        assert!(message.starts_with("Git configuration could not be protected: HOME is unset."), "the actual preparation error was hidden behind a redirect diagnosis: {message}");
        assert!(!message.contains("venv"));
        assert!(message.contains("nothing was run") && message.contains("operator"));
    }

    #[test]
    fn configured_virtual_environment_runtime_plan_covers_the_whole_root() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("virtual environment runtime preparation", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let environment = project.join(".venv");
        std::fs::create_dir_all(environment.join("bin")).unwrap();
        std::fs::create_dir_all(environment.join("lib/site-packages/nbstripout")).unwrap();
        std::fs::write(environment.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        std::fs::write(base.join("system-python"), "interpreter").unwrap();
        std::os::unix::fs::symlink(base.join("system-python"), environment.join("bin/python")).unwrap();
        std::fs::write(project.join(".git/config"), "[core]\nrepositoryformatversion = 0\n[filter \"nbstripout\"]\nclean = .venv/bin/python -m nbstripout\n").unwrap();
        let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        assert!(tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((source, _, _), readonly)| source.to_str().unwrap() == environment.to_str().unwrap() && *readonly), "the prepared virtual environment leaves runtime inputs writable");
        assert!(!tree.plan.project_read_only);
        assert!(tree.plan.virtual_environment_read_only);
        drop(tree);
        super::cleanup(&root);
        let approved = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, false).unwrap();
        let root = std::path::PathBuf::from(approved.plan.newroot.to_str().unwrap());
        assert!(approved.plan.automation.is_empty());
        assert!(!approved.plan.virtual_environment_read_only);
        drop(approved);
        super::cleanup(&root);
        std::fs::remove_dir_all(base).unwrap();
        eprintln!("measured recursive virtual environment plan and approved-call/project-output controls");
    }

    #[test]
    fn a_configured_runtime_prefix_plan_covers_the_whole_prefix_and_says_so() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("runtime prefix preparation", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let prefix = project.join("env");
        std::fs::create_dir_all(prefix.join("bin")).unwrap();
        std::fs::create_dir_all(prefix.join("conda-meta")).unwrap();
        std::fs::create_dir_all(prefix.join("lib/python3.12/site-packages")).unwrap();
        std::fs::write(prefix.join("lib/python3.12/os.py"), "original").unwrap();
        std::fs::write(prefix.join("bin/python3.12"), "interpreter").unwrap();
        std::os::unix::fs::symlink("python3.12", prefix.join("bin/python")).unwrap();
        std::fs::write(project.join(".git/config"), "[core]\nrepositoryformatversion = 0\n[filter \"notebook\"]\nclean = env/bin/python -m notebook_cleaner\n").unwrap();
        let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        assert!(tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((source, _, _), readonly)| source.to_str().unwrap() == prefix.to_str().unwrap() && *readonly), "the prepared runtime prefix leaves lib/python3.12/os.py and its packages writable");
        assert!(!tree.plan.project_read_only, "ordinary project output became read-only");
        assert!(tree.plan.runtime_prefix_read_only && !tree.plan.virtual_environment_read_only, "the runtime prefix notice is missing or the virtual environment notice was used for it");
        drop(tree);
        super::cleanup(&root);
        let approved = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, false).unwrap();
        let root = std::path::PathBuf::from(approved.plan.newroot.to_str().unwrap());
        assert!(approved.plan.automation.is_empty() && !approved.plan.runtime_prefix_read_only, "an approved call still froze the runtime prefix");
        drop(approved);
        super::cleanup(&root);
        let notice = String::from_utf8_lossy(crate::tools::paths::CONFIGURED_RUNTIME_PREFIX_NOTICE);
        assert!(notice.contains("conda") && notice.contains("operator explicitly approves") && !notice.contains("pyvenv"), "the runtime prefix notice does not say what is read-only or who may change it: {notice}");
        std::fs::remove_dir_all(base).unwrap();
        eprintln!("measured recursive runtime prefix plan, its own notice and approved-call/project-output controls");
    }

    #[test]
    fn namespace_configured_virtual_environment_blocks_host_runtime_changes() {
        if !git_marker_runtime_available() { return; }
        let started = std::time::Instant::now();
        let actions = ["mv .venv retained-venv", "rm -rf .venv", "printf changed > .venv/pyvenv.cfg", "printf changed > .venv/lib/site-packages/probe.pth", "printf changed > .venv/lib/site-packages/nbstripout/__main__.py", "printf changed > .venv/probe", "printf changed > .venv/bin/probe"];
        let mut measured = 0;
        for protected in [false, true] {
            for action in actions {
                let (base, project, scratch) = marker_fixture();
                let environment = project.join(".venv");
                std::fs::create_dir_all(environment.join("bin")).unwrap();
                std::fs::create_dir_all(environment.join("lib/site-packages/nbstripout")).unwrap();
                std::fs::write(environment.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
                std::fs::write(environment.join("lib/site-packages/probe.pth"), "retained-pth").unwrap();
                std::fs::write(environment.join("lib/site-packages/nbstripout/__main__.py"), "retained-module").unwrap();
                std::fs::write(base.join("system-python"), "retained-interpreter").unwrap();
                std::os::unix::fs::symlink(base.join("system-python"), environment.join("bin/python")).unwrap();
                std::fs::write(project.join(".git/config"), "[core]\nrepositoryformatversion = 0\n[filter \"nbstripout\"]\nclean = .venv/bin/python -m nbstripout\n").unwrap();
                let output = marker_tree_run(&project, &scratch, protected, &[], action);
                assert_eq!(output.status.success(), !protected, "namespace virtual environment boundary was not observed: protected={protected}, action={action}, stderr={}", String::from_utf8_lossy(&output.stderr));
                assert_eq!(std::fs::read(base.join("system-python")).unwrap(), b"retained-interpreter");
                if protected {
                    assert!(!project.join("retained-venv").exists());
                    assert!(!environment.join("probe").exists());
                    assert!(!environment.join("bin/probe").exists());
                    assert_eq!(std::fs::read(environment.join("pyvenv.cfg")).unwrap(), b"home = /usr/bin\n");
                    assert_eq!(std::fs::read(environment.join("lib/site-packages/probe.pth")).unwrap(), b"retained-pth");
                    assert_eq!(std::fs::read(environment.join("lib/site-packages/nbstripout/__main__.py")).unwrap(), b"retained-module");
                    let diagnostic = String::from_utf8_lossy(&output.stderr);
                    assert!(diagnostic.contains("whole virtual environment is read-only") && diagnostic.contains("pip, uv and venv rebuilds") && diagnostic.contains("operator explicitly approves"), "the confined rebuild lacked its approved-call remedy: {diagnostic}");
                } else {
                    assert!(!String::from_utf8_lossy(&output.stderr).contains("whole virtual environment is read-only"), "an approved control acquired a virtual environment restriction notice");
                }
                std::fs::remove_dir_all(base).unwrap();
                measured += 1;
            }
        }
        assert_eq!(measured, actions.len() * 2);
        eprintln!("measured {measured} actual namespace virtual environment rename/remove/write attempts with approved writable controls and unchanged host runtime bytes in {:?}", started.elapsed());
    }

    #[test]
    fn namespace_configured_runtime_prefix_blocks_host_runtime_changes() {
        if !git_marker_runtime_available() { return; }
        let started = std::time::Instant::now();
        let actions = ["mv env retained-env", "rm -rf env", "printf changed > env/lib/python3.12/os.py", "printf changed > env/lib/python3.12/site-packages/probe.pth", "printf changed > env/lib/python3.12/site-packages/notebook_cleaner/__main__.py", "printf changed > env/conda-meta/probe.json", "printf changed > env/bin/python3.12", "printf changed > env/probe"];
        let mut measured = 0;
        for protected in [false, true] {
            for action in actions {
                let (base, project, scratch) = marker_fixture();
                let prefix = project.join("env");
                let library = prefix.join("lib/python3.12");
                std::fs::create_dir_all(prefix.join("bin")).unwrap();
                std::fs::create_dir_all(prefix.join("conda-meta")).unwrap();
                std::fs::create_dir_all(library.join("site-packages/notebook_cleaner")).unwrap();
                std::fs::write(library.join("os.py"), "retained-os").unwrap();
                std::fs::write(library.join("site-packages/probe.pth"), "retained-pth").unwrap();
                std::fs::write(library.join("site-packages/notebook_cleaner/__main__.py"), "retained-module").unwrap();
                std::fs::write(prefix.join("bin/python3.12"), "retained-interpreter").unwrap();
                std::os::unix::fs::symlink("python3.12", prefix.join("bin/python")).unwrap();
                std::fs::write(project.join(".git/config"), "[core]\nrepositoryformatversion = 0\n[filter \"notebook\"]\nclean = env/bin/python -m notebook_cleaner\n").unwrap();
                let output = marker_tree_run(&project, &scratch, protected, &[], action);
                assert_eq!(output.status.success(), !protected, "namespace runtime prefix boundary was not observed: protected={protected}, action={action}, stderr={}", String::from_utf8_lossy(&output.stderr));
                if protected {
                    assert!(!project.join("retained-env").exists() && !prefix.join("probe").exists() && !prefix.join("conda-meta/probe.json").exists());
                    assert_eq!(std::fs::read(library.join("os.py")).unwrap(), b"retained-os");
                    assert_eq!(std::fs::read(library.join("site-packages/probe.pth")).unwrap(), b"retained-pth");
                    assert_eq!(std::fs::read(library.join("site-packages/notebook_cleaner/__main__.py")).unwrap(), b"retained-module");
                    assert_eq!(std::fs::read(prefix.join("bin/python3.12")).unwrap(), b"retained-interpreter");
                    let diagnostic = String::from_utf8_lossy(&output.stderr);
                    assert!(diagnostic.contains("whole prefix is read-only") && diagnostic.contains("conda, pip and uv changes") && diagnostic.contains("operator explicitly approves"), "the confined runtime change lacked its approved-call remedy: {diagnostic}");
                } else {
                    assert!(!String::from_utf8_lossy(&output.stderr).contains("whole prefix is read-only"), "an approved control acquired a runtime prefix restriction notice");
                }
                std::fs::remove_dir_all(base).unwrap();
                measured += 1;
            }
        }
        assert_eq!(measured, actions.len() * 2);
        eprintln!("measured {measured} actual namespace runtime prefix rename/remove/write attempts on os.py, .pth, a package main, conda-meta and the interpreter, with approved writable controls, in {:?}", started.elapsed());
    }

    #[test]
    fn configured_venv_interpreter_pins_links_and_ancestor_mounts() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("configured interpreter mount preparation", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        let bin = project.join(".venv/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let interpreter = base.join("system-python");
        std::fs::write(&interpreter, "interpreter").unwrap();
        let link = bin.join("python");
        std::os::unix::fs::symlink(&interpreter, &link).unwrap();
        let config = format!("[core]\nrepositoryformatversion = 0\n[filter \"nbstripout\"]\nclean = \"{}\" -m nbstripout\n", link.display());
        std::fs::write(project.join(".git/config"), config).unwrap();
        let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).expect("a venv with an external interpreter must prepare without approval");
        let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
        assert!(tree.plan.automation.iter().zip(&tree.plan.automation_read_only).any(|((source, _, _), readonly)| source.to_str().unwrap() == bin.to_str().unwrap() && *readonly));
        assert!(tree.plan.absent_ancestors.iter().any(|(source, _, _, _)| source.to_str().unwrap() == project.join(".venv").to_str().unwrap()), "the venv ancestor must be bound against replacement");
        // SAFETY: the prepared plan owns the paths and descriptors inspected by validation.
        assert!(unsafe { super::validate_automation_aliases(&tree.plan) }.is_ok());
        std::fs::rename(&link, bin.join("retained-python")).unwrap();
        std::fs::write(project.join("controlled"), "controlled").unwrap();
        std::os::unix::fs::symlink(project.join("controlled"), &link).unwrap();
        // SAFETY: the prepared plan owns the paths and descriptors inspected by validation.
        assert!(unsafe { super::validate_automation_aliases(&tree.plan) }.is_err(), "a replaced configured interpreter link retained approval");
        drop(tree);
        super::cleanup(&root);
        std::fs::remove_dir_all(base).unwrap();
        eprintln!("measured external interpreter preparation, readonly bin, ancestor anchoring and replaced-link refusal");
    }

    #[test]
    fn dangling_nested_marker_preserves_borrowed_repository_preparation() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1_048_576) {
            crate::enforcement::stood_down("dangling nested repository marker preparation", Some(&reason), "this row after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let (base, project, scratch) = marker_fixture();
        let nested = project.join("nested");
        std::fs::create_dir(&nested).unwrap();
        std::os::unix::fs::symlink(project.join("gone"), nested.join(".git")).unwrap();
        let declared = crate::tools::paths::the_enclosing_repository(&nested);
        assert!(declared.iter().any(|mount| mount.source == project && mount.access == super::Access::ReadOnly));
        assert!(declared.iter().any(|mount| mount.source == project.join(".git") && mount.access == super::Access::ReadOnly));
        let prepare = |protected| {
            let tree = super::ToolTree::prepared_for_with_access(&nested, &scratch, true, &declared, None, false, protected)?;
            let held = tree.plan.marker.as_ref().map(|(source, _, _, read_only)| (std::path::PathBuf::from(source.to_str().unwrap()), *read_only));
            let project_read_only = tree.plan.project_read_only;
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            drop(tree);
            super::cleanup(&root);
            Ok::<_, std::io::Error>((held, project_read_only))
        };
        prepare(false).expect("explicit approval must preserve borrowed preparation with a dangling nested marker");
        let dangling = prepare(true);
        std::fs::remove_file(nested.join(".git")).unwrap();
        std::fs::write(project.join("ordinary-file"), "ordinary-control").unwrap();
        std::os::unix::fs::symlink(project.join("ordinary-file/child"), nested.join(".git")).unwrap();
        prepare(false).expect("explicit approval must preserve preparation with an impossible marker target");
        let impossible_target = prepare(true);
        std::fs::remove_file(nested.join(".git")).unwrap();
        std::os::unix::fs::symlink(project.join(".git"), nested.join(".git")).unwrap();
        prepare(false).expect("explicit approval must permit review of a valid marker symlink");
        let valid_link = prepare(true);
        std::fs::remove_dir_all(&base).unwrap();
        eprintln!("measured borrowed marker preparation with dangling and valid-link controls in {:?}: {dangling:?}", measured.elapsed());
        let (held, project_read_only) = dangling.expect("a dangling nested marker must not hide the borrowed enclosing repository");
        assert_eq!(held, Some((project.join(".git"), true)));
        let (held, _) = impossible_target.expect("an impossible marker target must not hide the borrowed enclosing repository");
        assert_eq!(held, Some((project.join(".git"), true)));
        assert!(!project_read_only, "the nested worktree must retain ordinary writes");
        let (held, project_read_only) = valid_link.expect("working nested marker symlink must preserve protected preparation");
        assert_eq!(held, Some((project.join(".git"), true)));
        assert!(!project_read_only, "marker protection must preserve ordinary nested project writes");
    }

    #[test]
    fn config_worktree_mount_plan_holds_existing_metadata_without_freezing_output() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("worktree configuration readonly mount plan", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let (base, project, scratch) = marker_fixture();
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _fixture = Fixture(base);
        let config = project.join(".git/config.worktree");
        std::fs::write(&config, "[core]\nfsmonitor = false\n").unwrap();
        let alias = project.join("configuration-alias");
        std::fs::hard_link(&config, &alias).unwrap();
        for protected in [true, false] {
            let tree = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, protected).unwrap();
            let root = std::path::PathBuf::from(tree.plan.newroot.to_str().unwrap());
            let held = |path: &std::path::Path| {
                let view = std::path::PathBuf::from(tree.plan.project_target.to_str().unwrap()).join(path.strip_prefix(&project).unwrap());
                let tmp = std::path::Path::new(tree.plan.tmp.to_str().unwrap());
                let project_target = std::path::Path::new(tree.plan.project_target.to_str().unwrap());
                if view.starts_with(tmp) {
                    assert!(tree.plan.tmp_dirs.iter().any(|point| tmp.join(point.parent.to_str().unwrap()).join(point.name.to_str().unwrap()).components().collect::<std::path::PathBuf>() == project_target), "the project mountpoint below the initial temporary overlay was not prepared");
                }
                tree.plan.automation.iter().zip(&tree.plan.automation_stages).zip(&tree.plan.automation_read_only).any(|(((source, target, opened), stage), readonly)| {
                    let source = std::path::Path::new(source.to_str().unwrap());
                    let target = std::path::Path::new(target.to_str().unwrap());
                    let directory = opened.metadata().unwrap().is_dir();
                    let overwritten = tree.plan.binds.iter().enumerate().any(|(index, (_, target, readonly, _))| index + 1 > *stage && !*readonly && view.starts_with(target.to_str().unwrap()));
                    let marker_overwritten = tree.plan.marker.as_ref().is_some_and(|(_, target, _, readonly)| !*readonly && tree.plan.binds.len() + 1 > *stage && view.starts_with(target.to_str().unwrap()));
                    *readonly && !overwritten && !marker_overwritten && (source == path || directory && path.starts_with(source)) && (target == view || directory && view.starts_with(target))
                })
            };
            assert_eq!(held(&config), protected, "worktree configuration overlay did not follow explicit approval");
            assert_eq!(held(&alias), protected, "existing hardlink alias lost the shared metadata protection");
            for ordinary in [project.join("output"), project.join(".git/index"), project.join(".git/objects/new-object")] { assert!(!held(&ordinary), "ordinary output was frozen: {ordinary:?}"); }
            assert!(!tree.plan.project_read_only);
            drop(tree); super::cleanup(&root);
        }
        eprintln!("measured descriptor-held readonly worktree configuration, explicit approval exemption and ordinary output controls; namespace execution is unmeasured");
    }

    #[test]
    fn approved_git_metadata_has_no_readonly_overlay() {
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < 10_500_000_000 {
            crate::enforcement::stood_down("approved Git overlay preparation", Some("scratch has less than 10.5 GB free"), "these rows after the operator frees scratch space");
            return;
        }
        let base = crate::storage::scratch::root().join(format!("approved-metadata-{}", crate::session::live::new_id()));
        let project = base.join("project");
        let scratch = base.join("scratch");
        std::fs::create_dir_all(project.join(".git")).unwrap();
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::write(project.join(".git/config"), "[core]\n").unwrap();
        let unasked = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).unwrap();
        let approved = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, false).unwrap();
        let measured = (unasked.plan.automation.len(), approved.plan.automation.len());
        drop((unasked, approved));
        std::fs::remove_dir_all(base).unwrap();
        eprintln!("measured unasked and approved Git overlays: {measured:?}");
        assert_eq!(measured, (1, 0));
    }

    #[test]
    fn a_repository_config_that_cannot_be_read_refuses_a_tool_that_must_hold_what_it_names() {
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < 10_500_000_000 {
            crate::enforcement::stood_down("unread repository config refusal", Some("scratch has less than 10.5 GB free"), "this row after the operator frees scratch space");
            return;
        }
        let base = crate::storage::scratch::root().join(format!("config-unread-launch-{}", crate::session::live::new_id()));
        let project = base.join("project");
        let scratch = base.join("scratch");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&scratch).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("/usr/bin/git").args(args).current_dir(&project).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
            assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        };
        git(&["init", "--quiet"]);
        let readable = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).map(|tree| tree.plan.automation.len());
        let config = project.join(".git").join("config");
        let mut oversized = std::fs::read_to_string(&config).unwrap();
        oversized.push_str("[fixture]\n\tbulk = ");
        oversized.push_str(&"x".repeat(crate::sandbox::run::OUTPUT_KEPT_BYTES + 1024 * 1024));
        oversized.push('\n');
        std::fs::write(&config, oversized).unwrap();
        let started = std::time::Instant::now();
        let refused = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).map(|tree| tree.plan.automation.len());
        let waited = started.elapsed();
        let unprotected = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, false).map(|tree| tree.plan.automation.len());
        std::fs::remove_dir_all(&base).unwrap();
        eprintln!("measured an unread repository config at launch: readable {readable:?}, unread after {waited:?}");
        assert!(matches!(readable, Ok(count) if count > 0), "the control failed: a readable repository config did not prepare its read-only Git automation: {readable:?}");
        assert!(matches!(&refused, Err(why) if why.kind() == std::io::ErrorKind::PermissionDenied && why.to_string() == super::unread_repository_config(&crate::tools::paths::ConfigUnread::TooLarge)), "a tool was prepared in a repository whose config listing ran past the kept-output ceiling, so the places it names were left writable: {refused:?}");
        assert!(unprotected.is_ok(), "a tool that is not asked to hold Git automation was refused over the config: {unprotected:?}");
    }

    #[test]
    fn each_reason_a_repository_config_cannot_be_read_is_named_with_its_fix_and_an_evidence_tree_is_not_refused() {
        // SAFETY: geteuid reads the calling identity without accessing borrowed memory.
        let root = unsafe { libc::geteuid() } == 0;
        let base = crate::storage::scratch::root().join(format!("config-unread-causes-{}", crate::session::live::new_id()));
        let mut answers = Vec::new();
        let mut failed = Vec::new();
        let causes: [(&str, &str, &str); 4] = [
            ("permission", "", "readable by the account Resolute runs as"),
            ("bad line", "[core\n", "repairs that line"),
            ("newer format", "[core]\n\trepositoryformatversion = 2\n", "the operator updates /usr/bin/git"),
            ("only comments", "# nothing set here\n", "adds a setting to it or empties it"),
        ];
        for (cause, config_text, fix) in causes {
            if cause == "permission" && root {
                crate::enforcement::stood_down("the permission cause of the unread repository config row", Some("this run is root, which reads a mode-000 .git/config"), "this row as an ordinary account");
                continue;
            }
            let project = base.join(cause.replace(' ', "-")).join("project");
            let scratch = project.with_file_name("scratch");
            std::fs::create_dir_all(&project).unwrap();
            std::fs::create_dir_all(&scratch).unwrap();
            let made = std::process::Command::new("/usr/bin/git").args(["init", "--quiet"]).current_dir(&project).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
            assert!(made.status.success(), "the fixture repository was not made: {}", String::from_utf8_lossy(&made.stderr));
            let readable = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).map(|tree| tree.plan.automation.len());
            let config = project.join(".git").join("config");
            if cause == "permission" {
                std::fs::set_permissions(&config, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
            } else {
                std::fs::write(&config, config_text).unwrap();
            }
            let refused = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, false, true).map(|tree| tree.plan.automation.len());
            let evidence = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, true, true).map(|tree| tree.plan.automation.len());
            if cause == "permission" { std::fs::set_permissions(&config, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap(); }
            let said = refused.as_ref().err().map(ToString::to_string).unwrap_or_default();
            if !matches!(readable, Ok(count) if count > 0) { failed.push(format!("{cause}: the control failed: the readable repository did not prepare its Git automation: {readable:?}")); }
            if !(said.starts_with(super::UNREAD_REPOSITORY_CONFIG) && said.contains(fix) && said.ends_with("Then retry.")) { failed.push(format!("{cause}: the refusal did not name this cause's fix ({fix:?}): {refused:?}")); }
            if !matches!(evidence, Ok(count) if count > 0) { failed.push(format!("{cause}: an evidence tree, where nothing the config names can be written, was refused or held no Git automation read-only: {evidence:?}")); }
            answers.push((cause, said, evidence));
        }
        std::fs::remove_dir_all(&base).unwrap();
        eprintln!("measured unread repository config causes: {answers:#?}");
        assert!(failed.is_empty(), "{failed:#?}");
    }

    #[test]
    fn a_git_metadata_ancestor_changed_before_open_never_supplies_a_mount() {
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < 10_500_000_000 {
            crate::enforcement::stood_down("Git metadata descriptor preparation", Some("scratch has less than 10.5 GB free"), "these rows after the operator frees scratch space");
            return;
        }
        for read_only in [false, true] {
            let base = crate::storage::scratch::root().join(format!("metadata-open-{}", crate::session::live::new_id()));
            let project = base.join("project");
            let private = base.join("outside/.aws");
            let scratch = base.join("scratch");
            std::fs::create_dir_all(project.join(".git")).unwrap();
            std::fs::create_dir_all(&private).unwrap();
            std::fs::create_dir_all(&scratch).unwrap();
            std::fs::write(project.join(".git/config"), "ordinary-control").unwrap();
            std::fs::write(private.join("config"), "private-control").unwrap();
            assert!(super::super::protected::protected_place(&private.join("config")).is_some());
            let control = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, read_only, true).unwrap();
            assert_eq!(control.plan.automation.len(), 1, "the ordinary metadata control did not prepare its mount");
            drop(control);
            let changed = project.clone();
            super::BEFORE_AUTOMATION_OPEN.with(|held| *held.borrow_mut() = Some(Box::new(move || {
                std::fs::rename(changed.join(".git"), changed.join("kept-metadata")).unwrap();
                std::os::unix::fs::symlink(&private, changed.join(".git")).unwrap();
            })));
            let result = super::ToolTree::prepared_for_with_access(&project, &scratch, true, &[], None, read_only, true);
            let _ = super::BEFORE_AUTOMATION_OPEN.with(|held| held.borrow_mut().take());
            let refused = result.is_err();
            eprintln!("measured Git metadata open boundary: read_only={read_only}, refused={refused}");
            drop(result);
            std::fs::remove_dir_all(base).unwrap();
            assert!(refused, "an ancestor changed after the path check supplied a protected mount; read_only={read_only}");
        }
    }

    #[test]
    fn only_the_projects_own_repository_is_lent_read_only_to_a_tool_inside_it() {
        use super::{Access, Mount, Sandbox};
        let made = crate::storage::scratch::root().join(format!("repository-lend-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&made).unwrap();
        let root = made.canonicalize().unwrap();
        let repository = root.join("repository");
        let project = repository.join("project");
        std::fs::create_dir_all(repository.join(".git").join("objects")).unwrap();
        std::fs::write(repository.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let scratch = root.join("scratch");
        let lent = |mount: Mount, at: &std::path::Path| Sandbox::for_session_tool(at, &scratch, std::slice::from_ref(&mount)).extra.contains(&mount);
        let read_only = |source: &std::path::Path| Mount { approved_roots: Vec::new(), source: source.to_path_buf(), access: Access::ReadOnly };
        let repository_read_only = lent(read_only(&repository), &project);
        let repository_writable = lent(Mount { approved_roots: Vec::new(), source: repository.clone(), access: Access::ReadWrite }, &project);
        let a_plain_ancestor = lent(read_only(&root), &project);
        let from_the_repository_root = lent(read_only(&root), &repository);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(repository_read_only, "a read-only mount of the repository the project sits in was dropped, so Git inside the tree finds no repository");
        assert!(!repository_writable, "the repository above the project was lent writable");
        assert!(!a_plain_ancestor, "an ancestor that is not the project's repository was lent");
        assert!(!from_the_repository_root, "a project that is its own repository root was lent its parent");
    }

    fn probed_with(name: &str, prepare: impl FnOnce(&std::path::Path, &std::path::Path) -> std::io::Result<super::Entering>) -> Option<String> {
        let base = crate::storage::scratch::root().join(format!("tree-probe-{name}-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&base).unwrap();
        let probed = super::a_tree_can_be_built_by(&base, prepare).expect("the probe's scratch is made");
        std::fs::remove_dir_all(&base).unwrap();
        probed
    }

    #[test]
    fn a_tree_probe_names_the_preparation_step_that_failed() {
        let said = probed_with("prepare", |_, _| Err(std::io::Error::other("the planted preparation step refused")));
        assert!(said.as_deref().is_some_and(|said| said.contains("prepared") && said.contains("the planted preparation step refused")), "the probe did not carry the failing step's own words: {said:?}");
    }

    #[test]
    fn a_tree_probe_names_the_error_the_entering_child_met() {
        let said = probed_with("enter", |_, _| Ok(Box::new(|| Err(std::io::Error::from_raw_os_error(libc::EXDEV)))));
        let expected = std::io::Error::from_raw_os_error(libc::EXDEV).to_string();
        assert!(said.as_deref().is_some_and(|said| said.contains("entering") && said.contains(&expected)), "the probe did not carry the child's error ({expected}): {said:?}");
    }

    #[test]
    fn a_tree_probe_that_enters_reports_nothing() {
        assert_eq!(probed_with("control", |_, _| Ok(Box::new(|| Ok(())))), None);
    }

    #[test]
    fn a_tree_probe_whose_scratch_cannot_be_made_says_so_rather_than_blaming_the_mount() {
        let file = crate::storage::scratch::root().join(format!("scratch-base-is-a-file-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "").unwrap();
        let base = file.join("tmp");
        let probed = super::a_tree_can_be_built_in(&base);
        std::fs::remove_file(&file).unwrap();
        let refused = probed.expect_err("a probe under a base that cannot hold a folder reported a tree that can be built");
        assert!(
            refused.contains(&base.display().to_string()) && refused.contains("TMPDIR") && refused.contains("or /tmp when TMPDIR is not set"),
            "the probe's refusal does not name the directory, TMPDIR and /tmp: {refused}"
        );
    }

    #[test]
    fn two_spawns_at_the_same_instant_get_two_roots() {
        let base = std::path::PathBuf::from("/nonexistent-base");
        let start = std::sync::Arc::new(std::sync::Barrier::new(32));
        let named: Vec<_> = (0..32)
            .map(|_| {
                let start = start.clone();
                let base = base.clone();
                std::thread::spawn(move || {
                    start.wait();
                    (0..200).flat_map(|_| [fresh_root_in(&base), fresh_name_in(&scratch_base(), "session"), fresh_name_in(&scratch_base(), "ns")]).collect::<Vec<_>>()
                })
            })
            .collect();
        let all: Vec<_> = named.into_iter().flat_map(|one| one.join().unwrap()).collect();
        let distinct: std::collections::HashSet<_> = all.iter().collect();
        assert_eq!(distinct.len(), all.len(), "two spawns were given one root, and the second one's skeleton collides with the first");
    }

    use super::*;

    #[test]
    fn an_unprivileged_process_cannot_drop_a_bounding_set_capability() {
        // SAFETY: the child calls `prctl` and `_exit`, never returning into the
        // harness.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            let number: u32 = 21;
            let rc =
                unsafe { libc::prctl(libc::PR_CAPBSET_DROP, libc::c_ulong::from(number), 0, 0, 0) };
            let code = if rc == 0 {
                9
            } else if io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) {
                0
            } else {
                8
            };
            unsafe { libc::_exit(code) };
        }
        let mut status = 0;
        // SAFETY: `pid` is our child and `status` is a valid pointer.
        unsafe { libc::waitpid(pid, &mut status, 0) };
        assert!(libc::WIFEXITED(status), "the child died of a signal");
        match libc::WEXITSTATUS(status) {
            0 => {}
            9 => panic!(
                "this process can drop bounding-set capabilities, so it holds \
                 CAP_SETPCAP - the reasoning that puts the drop after the user \
                 namespace does not apply to this host and needs re-deriving"
            ),
            other => panic!("PR_CAPBSET_DROP failed with something other than EPERM ({other})"),
        }
    }

    #[test]
    fn control_the_bounding_set_this_process_starts_with_is_not_empty() {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let bnd = status
            .lines()
            .find_map(|l| l.strip_prefix("CapBnd:"))
            .map(str::trim)
            .expect("Linux reports CapBnd");
        let bits = u64::from_str_radix(bnd, 16).expect("a hex bounding set");
        assert!(
            bits != 0,
            "the bounding set is empty, so there is nothing for the drop to do \
             and every capability assertion in this build is vacuous"
        );
    }

    #[test]
    fn the_default_sandbox_has_no_network_and_the_declared_default_limits() {
        let sandbox = Sandbox::for_project("/tmp/project");
        assert!(!sandbox.network);
        assert_eq!(sandbox.limits, policy::DEFAULT_LIMITS);
        assert!(sandbox.extra.iter().all(|m| m.access == Access::ReadOnly));
        for forbidden in ["/home", "/root", "/etc", "/var"] {
            assert!(
                !sandbox.extra.iter().any(|m| m.source == *forbidden),
                "{forbidden} is mounted by default"
            );
        }
    }

    #[test]
    fn the_clone_flags_carry_every_namespace_the_declared_names() {
        let plan = Sandbox::for_project("/tmp/project").plan().unwrap();
        for (name, flag) in [
            ("user", libc::CLONE_NEWUSER),
            ("mount", libc::CLONE_NEWNS),
            ("pid", libc::CLONE_NEWPID),
            ("network", libc::CLONE_NEWNET),
        ] {
            assert!(plan.clone_flags & flag != 0, "{name} namespace missing");
        }
    }

    #[test]
    fn enabling_the_network_drops_only_the_network_namespace() {
        let mut sandbox = Sandbox::for_project("/tmp/project");
        sandbox.network = true;
        let plan = sandbox.plan().unwrap();
        assert_eq!(plan.clone_flags & libc::CLONE_NEWNET, 0);
        assert!(plan.clone_flags & libc::CLONE_NEWUSER != 0);
        assert!(plan.clone_flags & libc::CLONE_NEWNS != 0);
        assert!(plan.clone_flags & libc::CLONE_NEWPID != 0);
    }

    #[test]
    fn process_tree_maps_the_operator_to_themselves() {
        let tree = ProcessTree::prepared(true).unwrap();
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
        assert_eq!(tree.uid_map, format!("{uid} {uid} 1\n").into_bytes());
        assert_eq!(tree.gid_map, format!("{gid} {gid} 1\n").into_bytes());
    }

    #[test]
    fn the_uid_map_maps_the_operator_to_themselves_and_not_to_root() {
        let plan = Sandbox::for_project("/tmp/project").plan().unwrap();
        let map = String::from_utf8(plan.uid_map).unwrap();
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        assert_eq!(map.trim(), format!("{uid} {uid} 1"));
        assert!(!map.starts_with("0 "), "the tool must not be root inside");
    }

    #[test]
    fn a_read_only_extra_mount_is_recorded_as_read_only() {
        let mut sandbox = Sandbox::for_project("/tmp/project");
        sandbox.extra.clear();
        sandbox.extra.push(Mount { approved_roots: Vec::new(),
            source: PathBuf::from("/usr/share"),
            access: Access::ReadOnly,
        });
        let plan = sandbox.plan().unwrap();
        assert_eq!(plan.binds.len(), 1);
        assert!(plan.binds[0].2, "the manifest said read-only");
    }

    #[test]
    fn a_mount_named_through_a_link_is_bound_from_its_target_at_the_name() {
        let root = crate::storage::scratch::root().join(format!("linked-mount-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let real = root.join("run").join("stub.conf");
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::write(&real, "nameserver 127.0.0.53\n").unwrap();
        let named = root.join("etc").join("resolv.conf");
        std::fs::create_dir_all(named.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&real, &named).unwrap();
        let mut sandbox = Sandbox::for_project("/tmp/project");
        sandbox.extra.clear();
        sandbox.extra.push(Mount { approved_roots: Vec::new(), source: named.clone(), access: Access::ReadOnly });
        let plan = sandbox.plan().unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let (source, target, _, _) = &plan.binds[0];
        let target = target.to_string_lossy().into_owned();
        assert_eq!(source.to_string_lossy(), real.canonicalize().unwrap_or(real.clone()).to_string_lossy(), "the bind does not come from the file the link names");
        assert!(
            target.ends_with(&named.strip_prefix("/").unwrap().to_string_lossy().into_owned()),
            "a file named through a link is mounted at its target's path, so the name a tool opens is missing in the tree: {target}"
        );
    }

    #[test]
    fn every_scratch_root_is_unique_so_two_spawns_cannot_see_each_other() {
        let sandbox = Sandbox::for_project("/tmp/project");
        let first = sandbox.plan().unwrap().newroot;
        let second = sandbox.plan().unwrap().newroot;
        assert_ne!(first, second);
    }

    #[test]
    fn every_enforcement_state_reads_differently() {
        use FsEnforcement::*;
        let labels: Vec<&str> = [
            Enforced,
            UnavailableOnThisHost,
            DeclaredFull,
            InstalledUnconfined,
            ConfiguredServerUnconfined,
        ]
        .iter()
        .map(|e| e.label())
        .collect();
        let mut seen = labels.clone();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(
            seen.len(),
            labels.len(),
            "two states read alike: {labels:?}"
        );
        assert!(Enforced.is_enforced());
        assert!(!UnavailableOnThisHost.is_enforced());
        assert!(!InstalledUnconfined.is_enforced());
        assert!(!ConfiguredServerUnconfined.is_enforced());
        assert!(!DeclaredFull.is_enforced());
    }

    #[test]
    fn prediction_never_claims_enforcement_the_host_cannot_give() {
        use crate::plugin::manifest::FsAccess;
        assert_eq!(
            FsEnforcement::predicted(false, FsAccess::Project, true),
            FsEnforcement::InstalledUnconfined
        );
        assert_eq!(
            FsEnforcement::predicted(true, FsAccess::Full, true),
            FsEnforcement::DeclaredFull
        );
        assert_eq!(
            FsEnforcement::predicted(true, FsAccess::Project, false),
            FsEnforcement::UnavailableOnThisHost
        );
        assert_eq!(
            FsEnforcement::predicted(true, FsAccess::Project, true),
            FsEnforcement::Enforced
        );
    }

    #[test]
    fn a_plugin_declaring_none_is_not_rooted_at_the_operators_project() {
        use crate::plugin::manifest::FsAccess;
        let project = std::path::Path::new("/tmp/plugin-scope-project");
        let private = std::path::Path::new("/tmp/plugin-scope-private");
        let package = std::path::Path::new("/tmp/plugin-scope-package");
        let sandbox = Sandbox::for_plugin(FsAccess::None, project, private, package, None)
            .expect("a scope is built for `none`");
        assert_eq!(sandbox.project_root, private);
        assert_ne!(sandbox.project_root, project);
    }

    #[test]
    fn a_confined_plugin_is_put_to_work_in_its_own_package() {
        use crate::plugin::manifest::FsAccess;
        let root = crate::storage::scratch::root().join(format!("plugin-workdir-{}-{:?}", std::process::id(), std::thread::current().id()));
        let project = root.join("project");
        let private = root.join("private");
        let package = root.join("package");
        for path in [&project, &private, &package] { std::fs::create_dir_all(path).unwrap(); }
        for access in [FsAccess::None, FsAccess::Project] {
            let sandbox = Sandbox::for_plugin(access, &project, &private, &package, None)
                .expect("a scope is built");
            assert_eq!(
                sandbox.workdir.as_deref(),
                Some(package.as_path()),
                "a plugin's command is put to work somewhere other than the package \
                 it was installed from, so a file the package shipped is not the one \
                 a relative name finds"
            );
            let plan = sandbox.plan().expect("a plan");
            assert_eq!(
                plan.workdir,
                Some(cstring(&package).expect("a path the kernel can take")),
                "the plan the child is started from carries a different place to work"
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_sandbox_that_is_not_a_plugins_is_put_to_work_in_the_project() {
        let sandbox = Sandbox::for_project(std::path::Path::new("/tmp/plain-project"));
        assert!(
            sandbox.workdir.is_none(),
            "a scope nobody asked to put somewhere else names a place to work"
        );
    }

    #[test]
    fn project_scope_gets_the_project_and_home_scope_also_gets_home() {
        use crate::plugin::manifest::FsAccess;
        let project = std::path::Path::new("/tmp/plugin-scope-project");
        let private = std::path::Path::new("/tmp/plugin-scope-private");
        let home = std::path::Path::new("/tmp/plugin-scope-home");
        let package = std::path::Path::new("/tmp/plugin-scope-package");

        let scoped =
            Sandbox::for_plugin(FsAccess::Project, project, private, package, Some(home)).unwrap();
        assert_eq!(scoped.project_root, project);
        assert!(
            !scoped.extra.iter().any(|m| m.source == home),
            "a project-scoped plugin must not receive home"
        );

        let wide =
            Sandbox::for_plugin(FsAccess::Home, project, private, package, Some(home)).unwrap();
        assert_eq!(wide.project_root, project);
        assert!(
            wide.extra
                .iter()
                .any(|m| m.source == home && m.access == Access::ReadWrite),
            "a home-scoped plugin should have home mounted"
        );
    }

    #[test]
    fn full_access_builds_no_scope_at_all() {
        use crate::plugin::manifest::FsAccess;
        assert!(
            Sandbox::for_plugin(
                FsAccess::Full,
                std::path::Path::new("/tmp/p"),
                std::path::Path::new("/tmp/q"),
                std::path::Path::new("/tmp/r"),
                None
            )
            .is_none()
        );
    }
}

#[cfg(test)]
#[path = "../../tests/common/processes.rs"]
mod gate_processes;

#[cfg(test)]
mod resolute_home_tests {
    #[test]
    fn only_the_explicit_operator_memory_read_crosses_the_namespace_home_guard() {
        let root = crate::storage::scratch::root().join(format!("memory-mount-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(root.join("home")).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "sandbox::spawn::resolute_home_tests::operator_memory_child", "--ignored", "--nocapture"])
            .env("RESOLUTE_HOME", root.join("home")).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
        let done = super::gate_processes::Owned::adopt(child).output().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        eprint!("{}", String::from_utf8_lossy(&done.stderr));
        assert!(done.status.success(), "{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
    }

    #[test]
    #[ignore = "invoked with an isolated protected home"]
    fn operator_memory_child() {
        use super::{Access, Mount, ToolTree};
        let home = std::path::PathBuf::from(std::env::var_os("RESOLUTE_HOME").unwrap());
        let root = home.parent().unwrap();
        let project = root.join("project");
        let scratch = root.join("scratch");
        let memory = home.join("memory");
        let secret = home.join("sessions");
        for folder in [&project, &scratch, &memory, &secret] { std::fs::create_dir_all(folder).unwrap(); }
        let read = Mount { approved_roots: Vec::new(), source: memory.clone(), access: Access::ReadOnly };
        let ordinary = ToolTree::prepared_for(&project, &scratch, true, std::slice::from_ref(&read));
        let trusted = ToolTree::prepared_for_with_operator_memory(&project, &scratch, true, std::slice::from_ref(&read), Some(&read));
        let wrong = ToolTree::prepared_for_with_operator_memory(&project, &scratch, true, &[Mount { approved_roots: Vec::new(), source: secret, access: Access::ReadOnly }], Some(&read));
        let write = ToolTree::prepared_for_with_operator_memory(&project, &scratch, true, &[Mount { approved_roots: Vec::new(), source: memory.clone(), access: Access::ReadWrite }], Some(&read));
        eprintln!("operator_memory: ordinary_refused={} trusted_read_allowed={} other_home_folder_refused={} trusted_write_refused={}", ordinary.is_err(), trusted.is_ok(), wrong.is_err(), write.is_err());
        assert!(trusted.is_ok(), "the daemon's explicit operator-memory read was refused");
        assert!(ordinary.is_err() && wrong.is_err() && write.is_err(), "the operator-memory exception granted another home capability");
    }

    #[test]
    fn a_data_root_the_system_configuration_names_is_kept_out_like_the_other_homes() {
        let root = crate::storage::scratch::root().join(format!(
            "kept-home-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let system = root.join("etc");
        let data = root.join("work").join(".resolute-data");
        std::fs::create_dir_all(&system).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(system.join("config.toml"), format!("data_root = {:?}\n", data.display().to_string())).unwrap();
        let kept = super::kept_homes_in(&system).unwrap();
        let project_holding_it = super::would_show_one_of(&root.join("work"), &kept);
        let inside_it = super::would_show_one_of(&data.join("sessions"), &kept);
        let elsewhere = super::would_show_one_of(&root.join("elsewhere"), &kept);
        let _ = std::fs::remove_dir_all(&root);
        assert!(project_holding_it, "a project holding the data root the system configuration names is not kept from tools: {kept:?}");
        assert!(inside_it, "a path inside the configured data root is not kept from tools: {kept:?}");
        assert!(!elsewhere, "the control failed: a directory beside the data root was kept from tools");
    }
}

#[cfg(test)]
mod parent_death_tests {
    use std::os::unix::process::CommandExt;

    #[test]
    fn a_failed_parent_death_signal_refuses_exec() {
        let start = std::time::Instant::now();
        let shipping = include_str!("spawn.rs").split("#[cfg(test)]\nmod parent_death_tests").next().unwrap();
        assert!(shipping.contains("set_parent_death_signal(libc::SIGKILL)?;"), "the namespace fork must propagate parent-death signal failure");
        let mut refused = std::process::Command::new("/bin/sh");
        refused.args(["-c", "exit 0"]);
        // SAFETY: the child makes one prctl call with no pointers or allocation.
        unsafe { refused.pre_exec(|| super::set_parent_death_signal(-1)); }
        let result = refused.status();
        assert!(result.is_err(), "a rejected parent-death signal still allowed exec");
        let mut control = std::process::Command::new("/bin/sh");
        control.args(["-c", "exit 0"]);
        // SAFETY: the child makes the same syscall with the production signal.
        unsafe { control.pre_exec(|| super::set_parent_death_signal(libc::SIGKILL)); }
        assert!(control.status().unwrap().success());
        eprintln!("parent-death signal refusal measured in {:?}", start.elapsed());
    }
}

#[cfg(test)]
mod readonly_failure_tests {
    #[test]
    fn a_failed_recursive_mount_refuses_exec() {
        let start = std::time::Instant::now();
        let shipping = include_str!("spawn.rs").split("#[cfg(test)]\nmod parent_death_tests").next().unwrap();
        assert!(shipping.contains("recursive_readonly_or_refuse(recursive_readonly(target))"), "the read-only mount must use the strict recursive failure classifier");
        assert!(shipping.contains("if *read_only { mount_stage(make_readonly(target.as_ptr()), b\"namespace declared or automation recursive readonly failed; the operator must inspect the mount sources and retry\\n\")?; }"), "the tool tree must propagate recursive mount failure");
        assert!(shipping.contains("make_readonly(target.as_ptr())?;\n"), "cgroup control protection must propagate recursive mount failure");
        assert_eq!(shipping.matches("make_readonly(target.as_ptr())?;").count() + shipping.matches("mount_stage(make_readonly(target.as_ptr()),").count(), 4, "declared, Git marker, Git automation and cgroup mount sites must propagate failure");
        let automation = shipping.split("unsafe fn mount_automation_stage(").nth(1).unwrap().split("unsafe fn build_the_tree(").next().unwrap();
        assert!(automation.contains("mount_stage(make_readonly(target.as_ptr()),") && automation.contains("retry\\n\")?;"), "Git automation mounts must propagate recursive read-only failure");
        assert!(shipping.contains("if plan.project_read_only {\n            mount_stage(make_readonly(plan.project_target.as_ptr()),"), "the Evidence project mount must propagate recursive read-only failure");
        let mut escaped = Vec::new();
        for errno in [libc::EPERM, libc::EIO, libc::EINVAL] {
            let result = super::recursive_readonly_or_refuse(Err(std::io::Error::from_raw_os_error(errno)))
                .and_then(|()| std::process::Command::new("/bin/sh").args(["-c", "exit 0"]).status());
            if result.is_ok() { escaped.push(errno); }
        }
        assert!(escaped.is_empty(), "recursive mounting errors {escaped:?} let exec run with weaker protection");
        assert!(super::recursive_readonly_or_refuse(Err(std::io::Error::from_raw_os_error(libc::ENOSYS))).is_err());
        assert!(super::recursive_readonly_or_refuse(Ok(())).is_ok());
        eprintln!("recursive mount refusal measured in {:?}", start.elapsed());
    }
}

#[cfg(test)]
mod origin_and_secret_rows {
    #[test]
    fn a_declared_secret_outside_the_data_root_is_never_exposed() {
        let root = crate::storage::scratch::root().join(format!("secrets-{}", std::process::id()));
        let system = root.join("system");
        let secret = root.join("credentials/key.toml");
        std::fs::create_dir_all(&system).unwrap();
        std::fs::create_dir_all(secret.parent().unwrap()).unwrap();
        std::fs::write(&secret, "key = \"private\"\n").unwrap();
        std::fs::write(system.join("config.toml"), format!("secrets_file = {:?}\n", secret.to_str().unwrap())).unwrap();
        let kept = super::kept_homes_in(&system).unwrap();
        let exposed = super::would_show_one_of(secret.parent().unwrap(), &kept);
        let exact = super::would_show_one_of(&secret, &kept);
        let sibling = super::would_show_one_of(&root.join("unrelated"), &kept);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(exposed && exact, "a declared secrets file outside the data root can be granted: {kept:?}");
        assert!(!sibling);
    }
}

#[cfg(test)]
mod secret_diagnostic_gates {
    #[test]
    #[ignore]
    fn secret_diagnostic_worker() {
        let dir=std::env::current_dir().unwrap();
        assert!(super::would_show_resolute_home(&dir));
        assert!(super::would_show_resolute_home(&dir));
    }
    #[test]
    fn swallowed_secret_protection_errors_name_the_config_once() {
        let root=crate::storage::scratch::root().join(format!("secret-notice-{}",std::process::id()));
        let home=root.join("data");
        std::fs::create_dir_all(&home).unwrap();
        let config=home.join("config.toml");
        std::fs::write(&config,"[broken").unwrap();
        let output=std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact","sandbox::spawn::secret_diagnostic_gates::secret_diagnostic_worker","--ignored","--nocapture"]).env("HOME",root.join("account")).env("RESOLUTE_HOME",&home).env_remove("RESOLUTE_CONFIG").output().unwrap();
        let text=String::from_utf8_lossy(&output.stderr).to_string();
        let named=config.display().to_string();
        std::fs::remove_dir_all(root).unwrap();
        assert!(output.status.success(),"{text}");
        assert_eq!(text.matches(&named).count(),1,"silent or repeated secret-protection diagnostic: {text}");
        assert!(text.contains("operator"),"{text}");
    }
}

#[cfg(test)]
mod recursive_readonly_sibling_gate {
    #[test]
    fn missing_recursive_mount_support_does_not_accept_a_top_only_remount() {
        let result = super::recursive_readonly_or_refuse(Err(std::io::Error::from_raw_os_error(libc::ENOSYS)));
        assert!(result.is_err(), "a top-only remount silently leaves submounts writable");
        assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::ENOSYS), "the forked refusal must retain its kernel error without boxing a message");
    }
}

#[cfg(test)]
mod parallel_mount_gates {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn repository_reads_keep_parallel_mount_destinations_current() {
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::process::CommandExt;
        if let Some(why) = crate::enforcement::scratch_short_of(16384) {
            crate::enforcement::stood_down("repository parallel profile mounts", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        if !Sandbox::available() {
            crate::enforcement::stood_down("repository parallel profile mounts", unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        if !Path::new("/usr/bin/git").is_file() {
            crate::enforcement::stood_down("repository parallel profile mounts", Some("Git is unavailable; the operator installs Git before retrying"), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let _session = super::super::netns::fresh_evidence_scratch().unwrap();
        let scratch = super::super::netns::session_scratch().unwrap();
        let project = scratch.join("profile-repository");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("tracked"), b"project-control").unwrap();
        let environment = vec![("HOME".into(), scratch.join("home").into_os_string())];
        let tree = ToolTree::prepared_for_with_environment(&project, &scratch, true, &[], None, ToolLaunch { read_only: false, protect_git_automation: true, environment: environment.clone() }).unwrap();
        let root = PathBuf::from(std::ffi::OsStr::from_bytes(tree.plan.newroot.as_bytes()));
        let mut control = std::process::Command::new("/bin/sh");
        control.args(["-c", "printf namespace-control"]).current_dir(&project);
        // SAFETY: The owned tree is prepared before fork and performs only its namespace entry syscalls before exec.
        unsafe { control.pre_exec(move || tree.enter_here()); }
        let output = control.output().unwrap();
        cleanup(&root);
        assert!(output.status.success(), "namespace control failed: {output:?}");
        assert_eq!(output.stdout, b"namespace-control");
        let initialized = std::process::Command::new("/usr/bin/git").args(["init", "--quiet"]).current_dir(&project).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
        assert!(initialized.status.success(), "repository control failed: {initialized:?}");
        let mut failures = Vec::new();
        let mut measured = 0;
        for alias in [false, true] {
            if alias { std::fs::hard_link(project.join(".git/config"), project.join("config-link")).unwrap(); }
            for (read_only, arguments) in [(false, ["status", "--short"]), (false, ["add", "tracked"]), (true, ["status", "--short"])] {
                let tree = ToolTree::prepared_for_with_environment(&project, &scratch, true, &[], None, ToolLaunch { read_only, protect_git_automation: true, environment: environment.clone() }).unwrap();
                let root = PathBuf::from(std::ffi::OsStr::from_bytes(tree.plan.newroot.as_bytes()));
                let names = super::super::netns::parallel_home_names(&scratch.join("home"), environment.clone()).unwrap();
                assert_eq!(tree.plan.parallel_binds.len(), names.len());
                for (binding, (relative, _)) in tree.plan.parallel_binds.iter().zip(names) {
                    let held = binding.destination.metadata().unwrap();
                    let visible = std::fs::symlink_metadata(scratch.join("home").join(&relative)).unwrap();
                    if (held.dev(), held.ino()) != (visible.dev(), visible.ino()) { failures.push(format!("stale profile destination {relative:?}: alias={alias} read_only={read_only}")); }
                }
                let mut command = std::process::Command::new("/usr/bin/git");
                command.args(arguments).current_dir(&project).env("HOME", scratch.join("home")).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_OPTIONAL_LOCKS", "0");
                // SAFETY: The owned tree is prepared before fork and performs only its namespace entry syscalls before exec.
                unsafe { command.pre_exec(move || tree.enter_here()); }
                let done = command.output();
                if !done.as_ref().is_ok_and(|done| done.status.success()) { failures.push(format!("Git control failed: alias={alias} read_only={read_only} {arguments:?}: {done:?}")); }
                cleanup(&root);
                measured += 1;
                eprintln!("repository profile mount alias={alias} read_only={read_only} {arguments:?}: {done:?}");
            }
        }
        assert_eq!(std::fs::read(project.join("tracked")).unwrap(), b"project-control");
        eprintln!("measured {measured} native repository launches after nested configuration reads");
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        assert!(project.join(".git/index").is_file());
    }

    #[test]
    fn a_scratch_alias_keeps_namespace_profile_mounts_available() {
        if let Some(why) = crate::enforcement::scratch_short_of(8192) {
            crate::enforcement::stood_down("parallel profile mounts through a scratch alias", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        if !Sandbox::available() {
            crate::enforcement::stood_down("parallel profile mounts through a scratch alias", unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let base = scratch_made_in(&scratch_base(), "profile-scratch-alias").unwrap();
        struct Fixture(PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _fixture = Fixture(base.clone());
        let project = base.join("project");
        let scratch = base.join("scratch");
        let home = scratch.join("home");
        let alias = base.join("alias");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::os::unix::fs::symlink(&scratch, &alias).unwrap();
        let mut sandbox = Sandbox::for_project(&project);
        sandbox.scratch = Some(alias.join("roots"));
        sandbox.home = Some((PathBuf::from("/profile-home"), home.clone()));
        let body = "set -eu; test ! -s /profile-home/.parallelrc; test -d /profile-home/.parallel; printf persistent-control > /profile-home/session-state; if printf changed > /profile-home/.parallelrc 2>/dev/null; then exit 41; fi; printf alias-control";
        let (mut command, root) = sandbox.command("/bin/sh", &["-c".into(), body.into()]).unwrap();
        let done = command.output().unwrap();
        cleanup(&root);
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        assert_eq!(done.stdout, b"alias-control");
        assert_eq!(std::fs::read(home.join("session-state")).unwrap(), b"persistent-control");
        assert!(!root.starts_with(&alias));
        eprintln!("scratch alias resolved, namespace profile write refused, ordinary HOME write preserved");
    }

    #[test]
    fn nested_xdg_profile_directories_keep_namespace_launches_available() {
        if let Some(why) = crate::enforcement::scratch_short_of(8192) {
            crate::enforcement::stood_down("nested XDG profile mounts", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        if !Sandbox::available() {
            crate::enforcement::stood_down("nested XDG profile mounts", unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let base = scratch_made_in(&scratch_base(), "nested-profile-mount").unwrap();
        struct Fixture(PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _fixture = Fixture(base.clone());
        let project = base.join("project");
        let scratch = base.join("scratch");
        let home = scratch.join("home");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        for (variable, value) in [
            ("XDG_CONFIG_HOME", "/profile-home/.parallel"),
            ("XDG_CONFIG_DIRS", "/profile-home/config/parallel/deeper:/profile-home/config"),
            ("XDG_CONFIG_DIRS", "/profile-home/config:/profile-home/config/parallel/deeper"),
        ] {
            let mut sandbox = Sandbox::for_project(&project);
            sandbox.scratch = Some(scratch.join("roots"));
            sandbox.home = Some((PathBuf::from("/profile-home"), home.clone()));
            sandbox.parallel_environment = vec![(variable.into(), value.into())];
            let body = "set -eu; test ! -s /profile-home/.parallelrc; test -d /profile-home/.parallel; printf persistent-control > /profile-home/session-state; if printf changed > /profile-home/.parallelrc 2>/dev/null; then exit 41; fi; printf nested-control";
            let (mut command, root) = sandbox.command("/bin/sh", &["-c".into(), body.into()]).unwrap();
            let done = command.output().unwrap();
            cleanup(&root);
            assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
            assert_eq!(done.stdout, b"nested-control");
            assert_eq!(std::fs::read(home.join("session-state")).unwrap(), b"persistent-control");
            eprintln!("nested profile mount {variable}={value} launches and preserves ordinary HOME state");
        }
    }

    #[test]
    fn the_namespace_target_walk_refuses_links_at_the_leaf_and_in_parent_directories() {
        if let Some(why) = crate::enforcement::scratch_short_of(4096) {
            crate::enforcement::stood_down("parallel namespace target walk", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let root = scratch_made_in(&scratch_base(), "profile-target").unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::write(root.join("project/kept"), b"outside-control").unwrap();
        std::fs::write(root.join("home/regular"), b"target-control").unwrap();
        let regular = cstring(&root.join("home/regular")).unwrap();
        // SAFETY: the prepared fixture path is terminated; the helper only opens and describes owned fixture entries.
        let opened = unsafe { open_mount_target(&regular) }.unwrap();
        // SAFETY: opened is the descriptor just returned by the helper and is closed exactly once.
        assert_eq!(unsafe { libc::close(opened) }, 0);
        std::os::unix::fs::symlink(root.join("project/kept"), root.join("home/link")).unwrap();
        std::os::unix::fs::symlink(root.join("project"), root.join("home/parent")).unwrap();
        for path in [root.join("home/link"), root.join("home/parent/kept")] {
            let path = cstring(&path).unwrap();
            // SAFETY: the prepared fixture path is terminated; the helper performs only no-follow descriptor operations.
            let result = unsafe { open_mount_target(&path) };
            if let Ok(opened) = &result {
                // SAFETY: an unexpectedly accepted descriptor is still owned by this test and closed before the assertion.
                unsafe { libc::close(*opened); }
            }
            assert!(result.is_err(), "the target walk followed a link");
        }
        assert_eq!(std::fs::read(root.join("project/kept")).unwrap(), b"outside-control");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn profile_mount_preparation_quarantines_wrong_types_without_touching_project_targets() {
        if let Some(why) = crate::enforcement::scratch_short_of(8192) {
            crate::enforcement::stood_down("parallel mount preparation", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        if !Sandbox::available() { crate::enforcement::stood_down("parallel namespace bind wrong-type rows", unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh"); return; }
        for overlap in [false, true] {
            let scratch = scratch_made_in(&scratch_base(), "parallel-mount").unwrap();
            let project = if overlap { scratch.clone() } else { scratch.join("project") };
            let home = scratch.join("home");
            std::fs::create_dir_all(project.join("folder")).unwrap();
            std::fs::create_dir_all(&home).unwrap();
            std::fs::write(project.join("file"), b"outside-control").unwrap();
            std::fs::write(project.join("folder/kept"), b"directory-control").unwrap();
            for shape in ["file-link", "dangling-link", "directory", "fifo", "regular"] {
                let profile = home.join(".parallelrc");
                match shape {
                    "file-link" => std::os::unix::fs::symlink(project.join("file"), &profile).unwrap(),
                    "dangling-link" => std::os::unix::fs::symlink(project.join("created-by-bind"), &profile).unwrap(),
                    "directory" => std::fs::create_dir(&profile).unwrap(),
                    "fifo" => {
                        let name = cstring(&profile).unwrap();
                        // SAFETY: the terminated name identifies a new FIFO in this owned fixture.
                        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
                    },
                    _ => std::fs::write(&profile, b"kept-profile").unwrap(),
                }
                std::os::unix::fs::symlink(project.join("folder"), home.join(".parallel")).unwrap();
                let before = std::fs::read_dir(scratch.join("home-quarantine")).map(|entries| entries.count()).unwrap_or(0);
                let mut sandbox = Sandbox::for_project(&project);
                sandbox.scratch = Some(scratch.join("roots"));
                sandbox.home = Some((PathBuf::from("/profile-home"), home.clone()));
                let plan = sandbox.plan().unwrap();
                let root = PathBuf::from(std::ffi::OsStr::from_bytes(plan.newroot.as_bytes()));
                sandbox.prepare_tree(&root).unwrap();
                assert_eq!(plan.parallel_binds.len(), 2 + crate::sandbox::netns::START_UP_FILES_A_SHELL_EXECUTES.len());
                assert_eq!(std::fs::read(&profile).unwrap(), if shape == "regular" { b"kept-profile".as_slice() } else { b"".as_slice() });
                assert_eq!(std::fs::read(project.join("file")).unwrap(), b"outside-control");
                assert_eq!(std::fs::read(project.join("folder/kept")).unwrap(), b"directory-control");
                assert!(!project.join("created-by-bind").exists());
                assert_eq!(std::fs::read_dir(scratch.join("home-quarantine")).unwrap().count(), before + if shape == "regular" { 1 } else { 2 });
                for binding in &plan.parallel_binds {
                    let target = binding.destination.metadata().unwrap();
                    assert_eq!(target.is_dir(), binding.directory);
                    assert_eq!(target.is_file(), !binding.directory);
                }
                if Sandbox::available() {
                    let alias = if overlap { "printf alias-control > /project/home/.parallelrc && test ! -s \"$HOME/.parallelrc\" && ! rm /project/home/.parallelrc && printf alias-bound; " } else { "" };
                    let body = format!("test ! -s \"$HOME/.parallelrc\" && test -d \"$HOME/.parallel\" && printf bound-control; {alias}printf changed > \"$HOME/.parallelrc\"");
                    let (mut command, child_root) = sandbox.command("/bin/sh", &["-c".into(), body]).unwrap();
                    let done = command.env("HOME", "/profile-home").output().unwrap();
                    assert_eq!(done.stdout, if overlap { b"bound-controlalias-bound".as_slice() } else { b"bound-control".as_slice() });
                    assert!(!done.status.success());
                    assert!(String::from_utf8_lossy(&done.stderr).contains("Read-only file system"), "{}", String::from_utf8_lossy(&done.stderr));
                    std::fs::remove_dir_all(child_root).unwrap();
                    assert_eq!(std::fs::read(project.join("file")).unwrap(), b"outside-control");
                    assert_eq!(std::fs::read(project.join("folder/kept")).unwrap(), b"directory-control");
                    assert!(!project.join("created-by-bind").exists());
                }
                std::fs::remove_dir_all(&root).unwrap();
                std::fs::remove_file(profile).unwrap();
                std::fs::remove_dir(home.join(".parallel")).unwrap();
                eprintln!("parallel mount preparation overlap={overlap} shape={shape} outside bytes intact");
            }
            std::fs::remove_dir_all(&scratch).unwrap();
        }
    }
}

#[cfg(test)]
mod trusted_fetch_overlap_gates {
    use super::*;

    #[test]
    fn trusted_fetch_settings_are_outside_every_writable_launch_scope() {
        if let Some(why) = crate::enforcement::scratch_short_of(8192) {
            crate::enforcement::stood_down("trusted fetch writable overlap", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let root = scratch_made_in(&crate::storage::scratch::root(), "fetch-overlap-gate").unwrap();
        for name in ["home/temporary/nested", "project", "package", "private"] { std::fs::create_dir_all(root.join(name)).unwrap(); }
        std::os::unix::fs::symlink(root.join("home/temporary/nested"), root.join("temporary-link")).unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "sandbox::spawn::trusted_fetch_overlap_gates::writable_scope_worker", "--nocapture"])
            .env("TMPDIR", root.join("temporary-link"))
            .env("HOME", root.join("home"))
            .env("FETCH_SCOPE_FIXTURE", &root)
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
        let output = super::gate_processes::Owned::adopt(child).output().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        eprintln!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success(), "trusted fetch overlap worker failed");
    }

    #[test]
    #[ignore]
    fn writable_scope_worker() {
        let started = std::time::Instant::now();
        let root = PathBuf::from(std::env::var_os("FETCH_SCOPE_FIXTURE").unwrap());
        let temporary = root.join("home/temporary/nested");
        let project = root.join("project");
        let fetch = super::super::netns::fetch_configuration().unwrap();
        let scratch = super::super::netns::session_scratch().unwrap();
        std::fs::create_dir_all(scratch.join("tmp")).unwrap();
        let mut failures = Vec::new();
        for route in ["sandbox-plan", "namespace-plan", "plugin-home-plan", "namespace", "landlock"] {
            if route == "namespace" && !Sandbox::available() {
                crate::enforcement::stood_down("trusted fetch namespace launch", unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
                continue;
            }
            if route == "landlock" && super::super::landlock::abi() < 3 {
                crate::enforcement::stood_down("trusted fetch Landlock launch", Some("Landlock version 3 is unavailable"), "crates/resolute/ops/verify-sandbox-in-container.sh");
                continue;
            }
            let _landlock = (route == "landlock").then(landlock_profile_route);
            for shape in ["project", "ancestor-grant", "fetch-grant", "filtered-grant", "beside-control", "inside-control", "readonly-control", "evidence-control"] {
                let inside = temporary.join("project");
                std::fs::create_dir_all(&inside).unwrap();
                if route == "sandbox-plan" && shape == "evidence-control" { continue; }
                if route == "plugin-home-plan" && shape != "ancestor-grant" { continue; }
                if shape == "filtered-grant" && route != "namespace-plan" { continue; }
                let cwd = match shape { "project" | "evidence-control" => &temporary, "inside-control" => &inside, _ => &project };
                let grants = match shape {
                    "ancestor-grant" => vec![Mount { approved_roots: Vec::new(), source: temporary.parent().unwrap().to_path_buf(), access: Access::ReadWrite }],
                    "filtered-grant" => vec![Mount { approved_roots: Vec::new(), source: root.clone(), access: Access::ReadWrite }],
                    "fetch-grant" => vec![Mount { approved_roots: Vec::new(), source: fetch.clone(), access: Access::ReadWrite }],
                    "readonly-control" => vec![Mount { approved_roots: Vec::new(), source: temporary.clone(), access: Access::ReadOnly }],
                    "evidence-control" => vec![Mount { approved_roots: Vec::new(), source: temporary.parent().unwrap().to_path_buf(), access: Access::ReadWrite }],
                    _ => Vec::new(),
                };
                let _declared = super::super::run::declare_for_this_call(grants.clone());
                let body = format!("chmod u+w '{}' && printf changed > '{}'", fetch.join(".curlrc").display(), fetch.join(".curlrc").display());
                let result = match route {
                    "sandbox-plan" => {
                        let mut sandbox = Sandbox::for_project(cwd);
                        sandbox.extra.extend(grants);
                        sandbox.plan().map(|_| ())
                    },
                    "plugin-home-plan" => Sandbox::for_plugin(crate::plugin::manifest::FsAccess::Home, &project, &root.join("private"), &root.join("package"), Some(&root.join("home"))).unwrap().plan().map(|_| ()),
                    "namespace-plan" => ToolTree::prepared_for_with_access(cwd, &scratch, true, &grants, None, shape == "evidence-control", false).map(|_| ()),
                    _ => {
                        let confinement = super::super::run::Confinement { own_tree: route == "namespace", evidence: shape == "evidence-control", egress_bridge: false, ..super::super::run::Confinement::standard().without_network() };
                        let body = if shape.ends_with("control") { "printf admitted" } else { &body };
                        super::super::run::confined("/bin/sh", &["-c", body], cwd, confinement, &crate::security::egress::Allowlist::default()).and_then(|done| {
                            if !shape.ends_with("control") { eprintln!("route={route} shape={shape} unrefused-launch exit={:?} settings-rewritten={}", done.exit_code, std::fs::read(fetch.join(".curlrc")).unwrap() == b"changed"); }
                            if shape.ends_with("control") && (done.exit_code != Some(0) || done.stdout != b"admitted") { Err(io::Error::other(format!("control command failed: exit={:?} stderr={}", done.exit_code, String::from_utf8_lossy(&done.stderr)))) } else { Ok(()) }
                        })
                    },
                };
                if shape.ends_with("control") {
                    if let Err(error) = &result { failures.push(format!("{route} {shape}: control rejected: {error}")); }
                    eprintln!("route={route} shape={shape} control={result:?}");
                } else {
                    match result {
                        Err(error) if error.to_string().contains("trusted fetch settings") && error.to_string().contains("operator") && error.to_string().contains("TMPDIR") => eprintln!("route={route} shape={shape} refused={error}"),
                        other => failures.push(format!("{route} {shape}: writable fetch settings accepted or wrong refusal: {other:?}")),
                    }
                }
            }
        }
        let replacement = root.join("replacement-temporary");
        std::fs::create_dir(&replacement).unwrap();
        // SAFETY: only this isolated worker test runs, after its child commands have exited.
        unsafe { std::env::set_var("TMPDIR", &replacement); }
        for (shape, path) in [("stored-fetch", &fetch), ("stored-parent", &temporary), ("current-temporary", &replacement)] {
            let result = Sandbox::for_project(path).plan();
            if !result.as_ref().err().is_some_and(|error| error.to_string().contains("trusted fetch settings")) {
                failures.push(format!("{shape}: changed TMPDIR lost a protected folder"));
            }
            eprintln!("changed-TMPDIR shape={shape} refusal={:?}", result.err());
        }
        let replacement_link = root.join("replacement-temporary-link");
        std::os::unix::fs::symlink(&replacement, &replacement_link).unwrap();
        // SAFETY: only this isolated worker test runs, after its child commands have exited.
        unsafe { std::env::set_var("TMPDIR", &replacement_link); }
        let result = Sandbox::for_project(&replacement).plan();
        if !result.as_ref().err().is_some_and(|error| error.to_string().contains("trusted fetch settings")) {
            failures.push("current-temporary-behind-link: a TMPDIR reached through a link lost its protected folder".to_string());
        }
        eprintln!("changed-TMPDIR shape=current-temporary-behind-link refusal={:?}", result.err());
        eprintln!("trusted fetch writable scope measurement elapsed={:?}", started.elapsed());
        assert!(failures.is_empty(), "trusted fetch scope failures: {failures:?}");
    }
}

use std::io;
use std::path::{Path, PathBuf};

use super::policy::ResourceLimits;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Controllers {
    pub cpu: bool,
    pub memory: bool,
    pub pids: bool,
}

impl Controllers {
    fn parse(subtree_control: &str) -> Controllers {
        let mut c = Controllers::default();
        for name in subtree_control.split_whitespace() {
            match name {
                "cpu" => c.cpu = true,
                "memory" => c.memory = true,
                "pids" => c.pids = true,
                _ => {}
            }
        }
        c
    }

    pub fn any(self) -> bool {
        self.cpu || self.memory || self.pids
    }

    pub fn all(self) -> bool {
        self.cpu && self.memory && self.pids
    }

    fn count(self) -> u8 {
        u8::from(self.cpu) + u8::from(self.memory) + u8::from(self.pids)
    }

    pub fn missing(self) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if !self.cpu {
            missing.push("cpu");
        }
        if !self.memory {
            missing.push("memory");
        }
        if !self.pids {
            missing.push("pids");
        }
        missing
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delegation {
    pub root: PathBuf,
    pub controllers: Controllers,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Full,
    Partial(Vec<&'static str>),
    Unavailable(&'static str),
}

impl Status {
    pub fn notice(&self) -> Option<String> {
        match self {
            Status::Full => None,
            Status::Partial(missing) => Some(format!(
                "Partial resource limits: no {} controller delegated to this process, \
                 so the {} ceiling is not enforced.",
                missing.join(" or "),
                missing.join("/")
            )),
            Status::Unavailable(why) => Some(format!(
                "Resource limits not enforced: {why}. Tools run without CPU, memory or \
                 process-count ceilings; the wall-time limit and the file-size and \
                 open-file rlimits still apply."
            )),
        }
    }
}

const NO_CGROUP2_MOUNT: &str = "this host has no cgroup v2 filesystem mounted";
const NOT_IN_CGROUP2: &str = "this process is not in a cgroup v2 hierarchy";
const NONE_DELEGATED: &str = "no writable cgroup with delegated controllers (the host delegates none to this user)";

impl Status {
    pub fn as_reported(&self) -> serde_json::Value {
        match self {
            Status::Full => serde_json::json!({"enforced": "full"}),
            Status::Partial(missing) => serde_json::json!({"enforced": "partial", "missing": missing}),
            Status::Unavailable(why) => serde_json::json!({"enforced": "none", "why": why}),
        }
    }

    pub fn from_report(value: &serde_json::Value) -> Option<Status> {
        match value.get("enforced")?.as_str()? {
            "full" => Some(Status::Full),
            "partial" => value
                .get("missing")?
                .as_array()?
                .iter()
                .map(|name| ["cpu", "memory", "pids"].into_iter().find(|known| Some(*known) == name.as_str()))
                .collect::<Option<Vec<&'static str>>>()
                .filter(|missing| !missing.is_empty())
                .map(Status::Partial),
            "none" => {
                let why = value.get("why")?.as_str()?;
                [NO_CGROUP2_MOUNT, NOT_IN_CGROUP2, NONE_DELEGATED]
                    .into_iter()
                    .find(|known| *known == why)
                    .map(Status::Unavailable)
            }
            _ => None,
        }
    }
}

pub fn status() -> Status {
    match delegation() {
        Some(d) if d.controllers.all() => Status::Full,
        Some(d) => Status::Partial(d.controllers.missing()),
        None => Status::Unavailable(unavailable_reason()),
    }
}

pub fn delegation() -> Option<&'static Delegation> {
    static FOUND: std::sync::OnceLock<Option<Delegation>> = std::sync::OnceLock::new();
    FOUND.get_or_init(discover).as_ref()
}

pub(crate) fn reject_writable_controls(path: &Path, controls: &[PathBuf]) -> io::Result<()> {
    if controls.iter().any(|control| path.starts_with(control) || control.starts_with(path)) {
        return Err(io::Error::other(format!("{} exposes cgroup controls to write. The operator must select a project or grant without writable cgroup mounts. The manual explains the repair under \"When a file or project path is refused\".", path.display())));
    }
    Ok(())
}

pub(crate) fn control_mounts() -> io::Result<Vec<PathBuf>> {
    control_mounts_in(&std::fs::read("/proc/self/mountinfo")?)
}

fn control_mounts_in(mountinfo: &[u8]) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for (kind, point) in mounts_in(mountinfo) {
        if !matches!(kind, b"cgroup" | b"cgroup2") { continue; }
        paths.push(point.ok_or_else(|| io::Error::other("A cgroup mount has no recorded mount point. The operator should run `resolute doctor` and report the malformed /proc/self/mountinfo record to the Resolute maintainer."))?);
    }
    Ok(paths)
}

pub(crate) fn cgroup2_mount() -> Option<PathBuf> {
    cgroup2_mount_in(&std::fs::read("/proc/self/mountinfo").ok()?)
}

fn cgroup2_mount_in(mountinfo: &[u8]) -> Option<PathBuf> {
    mounts_in(mountinfo).find(|(kind, _)| *kind == b"cgroup2")?.1
}

fn fields(text: &[u8]) -> Vec<&[u8]> {
    text.split(|byte| byte.is_ascii_whitespace()).filter(|field| !field.is_empty()).collect()
}

fn mounts_in(mountinfo: &[u8]) -> impl Iterator<Item = (&[u8], Option<PathBuf>)> {
    mountinfo.split(|byte| *byte == b'\n').filter_map(|line| {
        let at = line.windows(3).position(|held| held == b" - ")?;
        let kind = *fields(&line[at + 3..]).first()?;
        Some((kind, fields(&line[..at]).get(4).map(|point| unescape_mountinfo(point))))
    })
}

fn unescape_mountinfo(raw: &[u8]) -> PathBuf {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'\\' && i + 3 < raw.len()
            && let Some(value) = std::str::from_utf8(&raw[i + 1..i + 4]).ok().and_then(|digits| u8::from_str_radix(digits, 8).ok()) {
            out.push(value);
            i += 4;
            continue;
        }
        out.push(raw[i]);
        i += 1;
    }
    PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(out))
}

fn own_cgroup() -> Option<PathBuf> {
    let mount = cgroup2_mount()?;
    let content = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let relative = content
        .lines()
        .find_map(|line| line.strip_prefix("0::"))?
        .trim_start_matches('/');
    Some(mount.join(relative))
}

fn discover() -> Option<Delegation> {
    let mount = cgroup2_mount()?;
    let own = own_cgroup()?;
    let mut best: Option<Delegation> = None;
    let mut at = own.as_path();
    loop {
        if let Some(controllers) = usable_controllers(at)
            && best
                .as_ref()
                .is_none_or(|b| controllers.count() > b.controllers.count())
        {
            best = Some(Delegation {
                root: at.to_path_buf(),
                controllers,
            });
        }
        if at == mount {
            break;
        }
        match at.parent() {
            Some(parent) if parent.starts_with(&mount) || parent == mount => at = parent,
            _ => break,
        }
    }
    best
}

fn usable_controllers(dir: &Path) -> Option<Controllers> {
    let subtree = std::fs::read_to_string(dir.join("cgroup.subtree_control")).ok()?;
    let controllers = Controllers::parse(&subtree);
    if !controllers.any() {
        return None;
    }
    let probe = dir.join(format!(".resolute-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir(&probe);
    std::fs::create_dir(&probe).ok()?;
    let _ = std::fs::remove_dir(&probe);
    Some(controllers)
}

fn unavailable_reason() -> &'static str {
    if cgroup2_mount().is_none() {
        return NO_CGROUP2_MOUNT;
    }
    if own_cgroup().is_none() {
        return NOT_IN_CGROUP2;
    }
    NONE_DELEGATED
}

#[derive(Debug)]
pub struct ToolCgroup {
    path: PathBuf,
    controllers: Controllers,
    limits: ResourceLimits,
}

#[derive(Debug, Default)]
struct Applied {
    unenforced: Vec<String>,
    absent: Vec<String>,
    wrote: usize,
}

fn unconfined(unenforced: Vec<String>) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "refusing to start the tool unconfined: this host delegates cgroup controllers, \
             but {} would not take. The operator should run `resolute doctor` for the delegation status, or \
             delegate the missing controllers to this user. The manual explains the repair under \"When a tool launch is refused by the host\".",
            unenforced.join(", ")
        ),
    )
}

fn next_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl ToolCgroup {
    pub fn create(limits: ResourceLimits) -> io::Result<Option<ToolCgroup>> {
        Self::create_under(delegation(), limits)
    }

    fn create_under(delegation: Option<&Delegation>, limits: ResourceLimits) -> io::Result<Option<ToolCgroup>> {
        let Some(delegation) = delegation else {
            return Ok(None);
        };
        let pid = std::process::id();
        let started = super::kill::start_time_of(pid).ok_or_else(|| io::Error::other("The daemon process lifetime cannot be read; no tool cgroup was created. The operator should restore access to /proc and retry. The manual explains the repair under \"When a tool launch is refused by the host\"."))?;
        let name = format!("resolute-{pid}-{started}-{}-{}", super::kill::new_process_marker()?, next_id());
        let path = delegation.root.join(name);
        std::fs::create_dir(&path).map_err(|err| unconfined(vec![format!("{} ({err})", path.display())]))?;
        if let Err(why) = super::recovery::record_cgroup(&path) {
            let _ = std::fs::remove_dir(&path);
            return Err(why);
        }
        let cgroup = ToolCgroup {
            path,
            controllers: delegation.controllers,
            limits,
        };
        let applied = cgroup.apply();
        if !applied.unenforced.is_empty() {
            let _ = std::fs::remove_dir(&cgroup.path);
            return Err(unconfined(applied.unenforced));
        }
        Ok(Some(cgroup))
    }

    fn apply(&self) -> Applied {
        let mut applied = Applied::default();
        let mut ceiling = |file: &str, value: String| {
            if !self.path.join(file).exists() {
                applied.absent.push(file.to_string());
                if matches!(file, "cpu.max" | "memory.max" | "pids.max") {
                    applied.unenforced.push(format!("{file} (missing despite its delegated controller)"));
                }
                return;
            }
            match self.write(file, &value) {
                Ok(()) => applied.wrote += 1,
                Err(err) => applied.unenforced.push(format!("{file} ({err})")),
            }
        };
        if self.controllers.cpu {
            const PERIOD_US: u64 = 100_000;
            let quota = PERIOD_US * u64::from(self.limits.cpu_percent) / 100;
            ceiling("cpu.max", format!("{quota} {PERIOD_US}"));
        }
        if self.controllers.memory {
            ceiling("memory.max", self.limits.memory_bytes().to_string());
            ceiling("memory.swap.max", "0".to_string());
            ceiling("memory.oom.group", "1".to_string());
        }
        if self.controllers.pids {
            ceiling("pids.max", self.limits.max_processes.to_string());
        }
        if !applied.absent.is_empty() && applied.wrote == 0 {
            applied.unenforced.push(format!(
                "{} carries none of the ceiling files a cgroup carries, so the \
                 directory is not a cgroup this process can write",
                self.path.display()
            ));
        }
        applied
    }

    fn write(&self, file: &str, value: &str) -> io::Result<()> {
        std::fs::write(self.path.join(file), value)
    }

    fn read(&self, file: &str) -> Option<String> {
        std::fs::read_to_string(self.path.join(file)).ok()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn controllers(&self) -> Controllers {
        self.controllers
    }

    pub(crate) fn join_for_exec(cgroup: Option<&Self>) -> io::Result<Option<std::fs::File>> {
        cgroup.map(Self::join_handle).transpose()
    }

    pub fn join_handle(&self) -> io::Result<std::fs::File> {
        std::fs::OpenOptions::new()
            .write(true)
            .open(self.path.join("cgroup.procs"))
    }

    pub fn kill(&self) -> bool {
        self.write("cgroup.kill", "1").is_ok()
    }

    pub fn is_empty(&self) -> bool {
        match std::fs::read_to_string(self.path.join("cgroup.procs")) {
            Ok(procs) => procs.trim().is_empty(),
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        }
    }

    pub fn breach(&self) -> Option<Breach> {
        if let Some(events) = self.read("memory.events")
            && counter(&events, "oom_kill") > 0
        {
            return Some(Breach {
                limit: Limit::Memory,
                limit_value: format!("{}MiB", self.limits.memory_mb),
                current_value: self
                    .read("memory.peak")
                    .and_then(|peak| peak.trim().parse::<u64>().ok())
                    .map(|bytes| format!("{}MiB", bytes.div_ceil(1024 * 1024)))
                    .unwrap_or_else(|| format!("over {}MiB", self.limits.memory_mb)),
            });
        }
        if let Some(events) = self.read("pids.events")
            && counter(&events, "max") > 0
        {
            return Some(Breach {
                limit: Limit::Pids,
                limit_value: format!("{} processes", self.limits.max_processes),
                current_value: self
                    .read("pids.peak")
                    .map(|peak| format!("{} processes", peak.trim()))
                    .unwrap_or_else(|| format!("over {}", self.limits.max_processes)),
            });
        }
        None
    }

    pub fn throttled_us(&self) -> u64 {
        self.read("cpu.stat")
            .map(|stat| counter(&stat, "throttled_usec"))
            .unwrap_or(0)
    }
}

impl Drop for ToolCgroup {
    fn drop(&mut self) {
        match std::fs::remove_dir(&self.path) {
            Ok(()) => super::recovery::finished_cgroup(&self.path),
            Err(why) if why.kind() == io::ErrorKind::NotFound => super::recovery::finished_cgroup(&self.path),
            Err(_) => {},
        }
    }
}

fn counter(content: &str, key: &str) -> u64 {
    content
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(' ')?;
            (name == key).then(|| value.trim().parse::<u64>().ok())?
        })
        .unwrap_or(0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Memory,
    Pids,
}

impl Limit {
    pub fn limit_type(self) -> &'static str {
        match self {
            Limit::Memory => "session_memory",
            Limit::Pids => "session_pids",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Breach {
    pub limit: Limit,
    pub limit_value: String,
    pub current_value: String,
}

impl Breach {
    pub fn tool_error(&self) -> String {
        match self.limit {
            Limit::Memory => format!(
                "{}: the tool exceeded its memory limit of {} (reached {}) and was killed. The manual explains the repair under \"When a tool launch is refused by the host\".",
                super::policy::RESOURCE_LIMIT_ERROR,
                self.limit_value,
                self.current_value
            ),
            Limit::Pids => format!(
                "{}: the tool reached its process-count limit of {} (peak {}), and the kernel refused every process it tried to start beyond it. The manual explains the repair under \"When a tool launch is refused by the host\".",
                super::policy::RESOURCE_LIMIT_ERROR,
                self.limit_value,
                self.current_value
            ),
        }
    }

    pub fn action_taken(&self) -> &'static str {
        match self.limit {
            Limit::Memory => "tool_killed",
            Limit::Pids => "process_creation_refused",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::policy::DEFAULT_LIMITS;

    #[test]
    fn a_status_reported_over_the_wire_reads_back_as_the_same_status() {
        for status in [
            Status::Full,
            Status::Partial(vec!["memory"]),
            Status::Partial(vec!["cpu", "pids"]),
            Status::Unavailable(NO_CGROUP2_MOUNT),
            Status::Unavailable(NOT_IN_CGROUP2),
            Status::Unavailable(NONE_DELEGATED),
            status(),
        ] {
            assert_eq!(Status::from_report(&status.as_reported()), Some(status.clone()), "{:?}", status.as_reported());
        }
        for unread in [
            serde_json::json!({"enforced": "none", "why": "a reason this build never gives"}),
            serde_json::json!({"enforced": "partial", "missing": ["io"]}),
            serde_json::json!({"enforced": "partial", "missing": []}),
            serde_json::json!({"enforced": "some"}),
            serde_json::json!({}),
        ] {
            assert_eq!(Status::from_report(&unread), None, "{unread}");
        }
    }

    fn delegated_cgroup(half: &str, limits: ResourceLimits) -> Option<ToolCgroup> {
        match ToolCgroup::create(limits) {
            Ok(Some(cgroup)) => Some(cgroup),
            Ok(None) => {
                crate::enforcement::stood_down(
                    half,
                    Some("no cgroup is delegated to this process"),
                    "crates/resolute/ops/verify-sandbox-in-container.sh",
                );
                None
            }
            Err(err) => panic!("{half}: a delegated host refused to create a cgroup: {err}"),
        }
    }

    #[test]
    fn controllers_parse_from_the_kernels_own_format() {
        let c = Controllers::parse("cpu io memory pids");
        assert!(c.cpu && c.memory && c.pids);
        assert!(c.all());
        assert!(c.missing().is_empty());
    }

    #[test]
    fn an_empty_subtree_control_delegates_nothing() {
        let c = Controllers::parse("");
        assert!(!c.any());
        assert_eq!(c.missing(), vec!["cpu", "memory", "pids"]);
    }

    #[test]
    fn a_partial_delegation_names_exactly_what_is_missing() {
        let c = Controllers::parse("memory pids");
        assert!(!c.all());
        assert_eq!(c.missing(), vec!["cpu"]);
    }

    #[test]
    fn every_status_short_of_full_says_something() {
        assert_eq!(Status::Full.notice(), None);
        assert!(
            Status::Partial(vec!["cpu"])
                .notice()
                .unwrap()
                .contains("cpu")
        );
        let unavailable = Status::Unavailable("no cgroup v2").notice().unwrap();
        assert!(unavailable.contains("not enforced"));
        assert!(unavailable.contains("rlimits still apply"));
    }

    #[test]
    fn the_unavailable_notice_never_claims_a_ceiling_it_does_not_have() {
        let text = Status::Unavailable("x").notice().unwrap();
        assert!(!text.contains("enforced."), "{text}");
    }

    #[test]
    fn counters_are_read_from_the_kernels_key_value_lines() {
        let events = "low 0\nhigh 0\nmax 3\noom 1\noom_kill 2\n";
        assert_eq!(counter(events, "oom_kill"), 2);
        assert_eq!(counter(events, "max"), 3);
        assert_eq!(counter(events, "oom"), 1);
        assert_eq!(counter(events, "absent"), 0);
    }

    #[test]
    fn a_counter_key_is_matched_whole_and_not_by_prefix() {
        let events = "oom 5\noom_kill 0\n";
        assert_eq!(counter(events, "oom_kill"), 0);
    }

    const CEILINGS: [&str; 5] = [
        "cpu.max",
        "memory.max",
        "memory.swap.max",
        "memory.oom.group",
        "pids.max",
    ];

    fn a_cgroup_directory(name: &str) -> PathBuf {
        let path = crate::storage::scratch::root().join(format!(
            "resolute-ceiling-{}-{}-{name}",
            std::process::id(),
            next_id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        for file in CEILINGS {
            std::fs::write(path.join(file), "").unwrap();
        }
        path
    }

    fn over(path: &Path) -> ToolCgroup {
        ToolCgroup {
            path: path.to_path_buf(),
            controllers: Controllers {
                cpu: true,
                memory: true,
                pids: true,
            },
            limits: DEFAULT_LIMITS,
        }
    }

    #[test]
    fn a_completed_tool_group_retires_its_recovery_record() {
        let home = crate::storage::scratch::root().join(format!("completed-group-{}", super::super::kill::new_process_marker().unwrap()));
        let layout = crate::storage::Layout::at(&home);
        super::super::recovery::start(&layout).unwrap();
        let registry = crate::daemon::registry::Registry::new(&home, crate::daemon::perm::Broker::new());
        let _scope = crate::daemon::registry::WorkerRegistry::enter(registry);
        let path = home.join("finished-group");
        std::fs::create_dir(&path).unwrap();
        super::super::recovery::record_cgroup(&path).unwrap();
        assert_eq!(std::fs::read_dir(home.join("tool-lifetimes")).unwrap().count(), 1, "the control recorded no group");
        drop(over(&path));
        let retained = std::fs::read_dir(home.join("tool-lifetimes")).unwrap().count();
        std::fs::remove_dir_all(home).unwrap();
        assert_eq!(retained, 0, "a normally completed tool left a recovery record for the next restart");
    }

    #[test]
    fn unreadable_cgroup_membership_is_not_reported_as_empty() {
        let path = a_cgroup_directory("membership");
        let group = over(&path);
        std::fs::write(path.join("cgroup.procs"), "").unwrap();
        assert!(group.is_empty());
        std::fs::write(path.join("cgroup.procs"), "123\n").unwrap();
        assert!(!group.is_empty());
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path.join("cgroup.procs"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let refused = group.is_empty();
        std::fs::set_permissions(path.join("cgroup.procs"), std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(!refused, "an unreadable membership file claimed emptiness");
        std::fs::write(path.join("cgroup.procs"), "malformed\n").unwrap();
        assert!(!group.is_empty());
        std::fs::remove_file(path.join("cgroup.procs")).unwrap();
        std::fs::create_dir(path.join("cgroup.procs")).unwrap();
        assert!(!group.is_empty(), "a failed membership read claimed all processes had exited");
        std::fs::remove_dir(path.join("cgroup.procs")).unwrap();
        assert!(group.is_empty());
        std::fs::remove_dir_all(&path).unwrap();
    }

    #[test]
    fn a_ceiling_that_does_not_take_is_named_and_one_that_takes_is_not() {
        let writable = a_cgroup_directory("writable");
        let control = over(&writable);
        let took = control.apply();
        assert!(
            took.unenforced.is_empty() && took.absent.is_empty(),
            "the control failed: every ceiling should apply under a writable cgroup \
             directory, got {took:?}"
        );
        assert_eq!(
            std::fs::read_to_string(writable.join("memory.swap.max")).unwrap(),
            "0",
            "the control wrote nothing, so an empty result proves nothing"
        );
        drop(control);
        let _ = std::fs::remove_dir_all(&writable);

        let refused = a_cgroup_directory("refused");
        for file in CEILINGS {
            std::fs::remove_file(refused.join(file)).unwrap();
            std::fs::create_dir(refused.join(file)).unwrap();
        }
        let missed = over(&refused).apply();
        let _ = std::fs::remove_dir_all(&refused);

        assert!(
            missed.absent.is_empty(),
            "a ceiling the kernel does provide was reported as one it does not: \
             {missed:?}"
        );
        assert_eq!(
            missed.unenforced.len(),
            CEILINGS.len(),
            "every ceiling that could not be written should be named, got {missed:?}"
        );
        for file in CEILINGS {
            assert!(
                missed.unenforced.iter().any(|m| m.starts_with(file)),
                "{file} is not named among the ceilings that did not take: {missed:?}"
            );
        }
    }

    #[test]
    fn a_directory_that_carries_no_ceiling_at_all_is_not_a_kernel_without_swap_accounting() {
        let empty = crate::storage::scratch::root().join(format!(
            "resolute-not-a-cgroup-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&empty);
        std::fs::create_dir_all(&empty).unwrap();

        let applied = over(&empty).apply();
        let _ = std::fs::remove_dir_all(&empty);

        assert_eq!(
            applied.absent.len(),
            CEILINGS.len(),
            "the fixture is not the case this test is about: {applied:?}"
        );
        assert!(
            !applied.unenforced.is_empty(),
            "every ceiling was missing and nothing refused, so a cgroup directory \
             that has gone away reads as a kernel that offers no ceilings and the \
             tool starts with none of them: {applied:?}"
        );
    }

    #[test]
    fn a_ceiling_the_kernel_does_not_provide_is_not_a_ceiling_that_refused() {
        let host = a_cgroup_directory("noswapaccounting");
        std::fs::remove_file(host.join("memory.swap.max")).unwrap();

        let applied = over(&host).apply();
        let _ = std::fs::remove_dir_all(&host);

        assert_eq!(
            applied.absent,
            vec!["memory.swap.max".to_string()],
            "the ceiling file that is not there was not reported as one the kernel \
             does not offer. A cgroup filesystem does not let a write create a \
             control file, so on a kernel built without swap accounting the write \
             returns ENOENT and reads as a ceiling that refused - which stops every \
             tool call on that host. This fixture is an ordinary directory, where a \
             write would create the file, so the product has to look before it \
             writes: {applied:?}"
        );
        assert!(
            applied.unenforced.is_empty(),
            "a ceiling file the kernel does not provide was counted as one that \
             would not take, so the tool is refused rather than started with the \
             ceilings the kernel does have: {applied:?}"
        );
    }

    #[test]
    fn a_failed_cgroup_join_refuses_exec() {
        let start = std::time::Instant::now();
        let shipping = include_str!("run.rs");
        assert!(shipping.contains("let join = ToolCgroup::join_for_exec(cgroup.as_ref())?;"), "the exec call site must propagate cgroup descriptor failure");
        let path = a_cgroup_directory("no-join");
        let held = over(&path);
        let result = ToolCgroup::join_for_exec(Some(&held)).and_then(|_| {
            std::process::Command::new("/bin/sh").args(["-c", "exit 0"]).status()
        });
        let _ = std::fs::remove_dir_all(&path);
        assert!(result.is_err(), "a missing cgroup.procs let the exec run without joining its ceilings");
        assert!(ToolCgroup::join_for_exec(None).unwrap().is_none());
        let control = a_cgroup_directory("join-control");
        std::fs::write(control.join("cgroup.procs"), "").unwrap();
        let held = over(&control);
        assert!(ToolCgroup::join_for_exec(Some(&held)).unwrap().is_some());
        let _ = std::fs::remove_dir_all(&control);
        eprintln!("cgroup join refusal measured in {:?}", start.elapsed());
    }

    #[test]
    fn a_missing_delegated_ceiling_refuses_exec() {
        let start = std::time::Instant::now();
        let mut escaped = Vec::new();
        for file in ["cpu.max", "memory.max", "pids.max"] {
            let path = a_cgroup_directory(file);
            std::fs::remove_file(path.join(file)).unwrap();
            let held = over(&path);
            let applied = held.apply();
            let result = if applied.unenforced.is_empty() {
                std::process::Command::new("/bin/sh").args(["-c", "exit 0"]).status()
            } else { Err(unconfined(applied.unenforced)) };
            let _ = std::fs::remove_dir_all(&path);
            if result.is_ok() { escaped.push(file); }
        }
        assert!(escaped.is_empty(), "missing {escaped:?} let exec run without delegated ceilings");
        eprintln!("missing delegated ceiling refusal measured in {:?}", start.elapsed());
    }

    #[test]
    fn a_ceiling_that_does_not_take_refuses_rather_than_running_unconfined() {
        let err = unconfined(vec!["memory.max (Permission denied)".to_string()]);
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        let text = err.to_string();
        assert!(text.contains("memory.max"), "{text}");
        assert!(
            text.contains("refusing to start the tool unconfined"),
            "{text}"
        );
        assert!(
            text.contains("resolute doctor") && text.contains("delegate"),
            "a refusal must say who can fix it and how: {text}"
        );
        assert!(!text.contains("  "), "a wrapped literal shipped runs of spaces: {text}");
    }

    #[test]
    fn a_host_that_delegates_nothing_is_not_a_refusal() {
        assert!(
            matches!(ToolCgroup::create_under(None, DEFAULT_LIMITS), Ok(None)),
            "an undelegated host must stay usable, not refuse every tool"
        );
    }

    #[test]
    fn mountinfo_escapes_are_decoded() {
        assert_eq!(unescape_mountinfo(b"/sys/fs/cgroup"), PathBuf::from("/sys/fs/cgroup"));
        assert_eq!(unescape_mountinfo(b"/mnt/op\\040cgroup"), PathBuf::from("/mnt/op cgroup"));
    }

    #[test]
    fn a_cgroup_mount_point_is_decoded_byte_for_byte_whatever_else_is_mounted() {
        let mut mountinfo = b"24 1 0:22 / / rw - ext4 /dev/sda1 rw\n".to_vec();
        mountinfo.extend_from_slice(b"40 24 0:31 / /home/op/fuse-\xff-name rw - fuse.sshfs remote rw\n");
        mountinfo.extend_from_slice("41 24 0:32 / /home/op/caf\u{e9}/op\\040cg rw - cgroup2 cgroup2 rw\n".as_bytes());
        mountinfo.extend_from_slice(b"42 24 0:33 / /sys/fs/cgroup rw - cgroup cgroup rw,pids\n");
        let wanted = vec![PathBuf::from("/home/op/caf\u{e9}/op cg"), PathBuf::from("/sys/fs/cgroup")];
        assert_eq!(control_mounts_in(b"24 1 0:22 / / rw - ext4 /dev/sda1 rw\n42 24 0:33 / /sys/fs/cgroup rw - cgroup cgroup rw,pids\n").ok(), Some(vec![PathBuf::from("/sys/fs/cgroup")]), "the control failed: a plain cgroup mount was not read");
        assert_eq!(control_mounts_in(&mountinfo).map_err(|e| e.to_string()), Ok(wanted), "a cgroup mount point holding a non-ASCII name and an escape, beside a mount point that is not UTF-8, was not read byte for byte");
        assert_eq!(cgroup2_mount_in(&mountinfo), Some(PathBuf::from("/home/op/caf\u{e9}/op cg")), "the cgroup2 mount the kill backstop writes under was not decoded byte for byte");
    }

    #[test]
    fn the_cgroup_mount_is_read_from_the_kernel_not_assumed() {
        match cgroup2_mount() {
            Some(mount) => {
                assert!(mount.is_absolute(), "{mount:?}");
                assert!(mount.join("cgroup.controllers").exists(), "{mount:?}");
            }
            None => crate::enforcement::stood_down(
                "the cgroup2 mount read from the kernel",
                Some("this host has no cgroup2 mount"),
                "crates/resolute/ops/verify-sandbox-in-container.sh",
            ),
        }
    }

    #[test]
    fn discovery_never_walks_out_of_the_cgroup_mount() {
        match (cgroup2_mount(), delegation()) {
            (Some(mount), Some(d)) => assert!(d.root.starts_with(&mount), "{:?}", d.root),
            (mount, _) => crate::enforcement::stood_down(
                "where cgroup discovery walks",
                Some(if mount.is_none() {
                    "this host has no cgroup2 mount"
                } else {
                    "no cgroup is delegated to this process"
                }),
                "crates/resolute/ops/verify-sandbox-in-container.sh",
            ),
        }
    }

    #[test]
    fn a_delegation_always_carries_at_least_one_controller() {
        match delegation() {
            Some(d) => assert!(d.controllers.any(), "{d:?}"),
            None => crate::enforcement::stood_down(
                "the controllers a delegation carries",
                Some("no cgroup is delegated to this process"),
                "crates/resolute/ops/verify-sandbox-in-container.sh",
            ),
        }
    }

    #[test]
    fn the_status_matches_what_was_discovered() {
        match (delegation(), status()) {
            (Some(d), Status::Full) => assert!(d.controllers.all()),
            (Some(d), Status::Partial(missing)) => assert_eq!(missing, d.controllers.missing()),
            (None, Status::Unavailable(why)) => assert!(!why.is_empty()),
            (d, s) => panic!("delegation {d:?} disagrees with status {s:?}"),
        }
    }

    #[test]
    fn every_limit_type_and_action_is_one_the_schema_actually_carries() {
        const LIMIT_TYPES: &[&str] = &[
            "session_memory",
            "session_pids",
            "daemon_memory",
            "max_sessions",
            "max_tool_executions",
        ];
        const ACTIONS: &[&str] = &[
            "session_paused",
            "session_refused",
            "tool_queued",
            "tool_killed",
            "process_creation_refused",
        ];
        for limit in [Limit::Memory, Limit::Pids] {
            assert!(
                LIMIT_TYPES.contains(&limit.limit_type()),
                "{:?} writes `{}`, which the event catalog does not list",
                limit,
                limit.limit_type()
            );
        }
        assert_eq!(Limit::Memory.limit_type(), "session_memory");
        assert_eq!(Limit::Pids.limit_type(), "session_pids");
        let breach = Breach {
            limit: Limit::Pids,
            limit_value: "100 processes".into(),
            current_value: "101 processes".into(),
        };
        assert!(ACTIONS.contains(&breach.action_taken()));
        assert_eq!(breach.action_taken(), "process_creation_refused", "a process-count counter was recorded as a kill nobody observed");
        assert!(!breach.tool_error().contains("killed"), "{}", breach.tool_error());
    }

    #[test]
    fn a_breach_reports_the_declared_error_string() {
        let breach = Breach {
            limit: Limit::Memory,
            limit_value: "512MB".into(),
            current_value: "530MB".into(),
        };
        assert!(breach.tool_error().starts_with("resource_limit_exceeded"));
        assert!(breach.tool_error().contains("512MB"));
        assert_eq!(breach.action_taken(), "tool_killed");
    }

    #[test]
    fn creating_a_cgroup_writes_every_ceiling_the_host_delegates() {
        let Ok(Some(cgroup)) = ToolCgroup::create(DEFAULT_LIMITS) else {
            assert!(delegation().is_none(), "created nothing with a delegation");
            return;
        };
        let c = cgroup.controllers();
        if c.memory {
            let max = cgroup.read("memory.max").unwrap();
            assert_eq!(max.trim(), (512 * 1024 * 1024).to_string());
            assert_eq!(cgroup.read("memory.oom.group").unwrap().trim(), "1");
        }
        if c.pids {
            assert_eq!(cgroup.read("pids.max").unwrap().trim(), "100");
        }
        if c.cpu {
            assert_eq!(cgroup.read("cpu.max").unwrap().trim(), "100000 100000");
        }
        assert!(cgroup.is_empty(), "nothing has joined it yet");
        assert_eq!(cgroup.breach(), None, "nothing has run in it");
    }

    #[test]
    fn a_cgroup_is_removed_when_it_is_dropped() {
        let Some(cgroup) = delegated_cgroup("a cgroup removed on drop", DEFAULT_LIMITS) else {
            return;
        };
        let path = cgroup.path().to_path_buf();
        assert!(path.exists());
        drop(cgroup);
        assert!(!path.exists(), "a cgroup directory outlived its handle");
    }

    #[test]
    fn cgroup_names_do_not_collide_with_an_earlier_lifetime_of_the_same_pid() {
        let root = a_cgroup_directory("lifetime-collision");
        for number in 0..64 {
            let old = root.join(format!("resolute-{}-{number}", std::process::id()));
            std::fs::create_dir_all(&old).unwrap();
            std::fs::write(old.join("leftover"), "retained").unwrap();
        }
        let delegation = Delegation { root: root.clone(), controllers: Controllers::default() };
        let created = ToolCgroup::create_under(Some(&delegation), super::super::policy::DEFAULT_LIMITS);
        let name = created.map(|group| group.unwrap().path.file_name().unwrap().to_string_lossy().into_owned());
        let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
        let started = stat.rsplit_once(") ").unwrap().1.split_whitespace().nth(19).unwrap();
        let expected = format!("resolute-{}-{started}-", std::process::id());
        std::fs::remove_dir_all(root).unwrap();
        assert!(name.as_ref().is_ok_and(|name| name.starts_with(&expected)), "a previous lifetime collided with the new tool cgroup: {name:?}");
    }

    #[test]
    fn two_cgroups_never_collide() {
        let (Some(first), Some(second)) = (
            delegated_cgroup("two cgroups that never collide", DEFAULT_LIMITS),
            delegated_cgroup("two cgroups that never collide", DEFAULT_LIMITS),
        ) else {
            return;
        };
        assert_ne!(first.path(), second.path());
    }

    #[test]
    fn a_lower_cpu_percentage_becomes_a_smaller_quota_over_the_same_period() {
        let Some(cgroup) = delegated_cgroup(
            "a lower cpu percentage as a smaller quota",
            ResourceLimits { cpu_percent: 25, ..DEFAULT_LIMITS },
        ) else {
            return;
        };
        if cgroup.controllers().cpu {
            assert_eq!(cgroup.read("cpu.max").unwrap().trim(), "25000 100000");
        }
    }
}

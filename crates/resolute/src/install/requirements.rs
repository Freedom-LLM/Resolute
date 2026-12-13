use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tier {
    pub name: &'static str,
    pub ram_gb: u64,
    pub disk_gb: u64,
    pub cores: usize,
    pub sessions: &'static str,
}

pub const MINIMUM: Tier = Tier {
    name: "minimum",
    ram_gb: 4,
    disk_gb: 20,
    cores: 1,
    sessions: "1 only",
};

pub const RECOMMENDED: Tier = Tier {
    name: "recommended",
    ram_gb: 16,
    disk_gb: 50,
    cores: 4,
    sessions: "multiple",
};

pub const POWER_USER: Tier = Tier {
    name: "power user",
    ram_gb: 32,
    disk_gb: 100,
    cores: 8,
    sessions: "many",
};

const GB: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Arch {
    X86_64,
    Aarch64,
    Unsupported(String),
}

impl Arch {
    pub fn current() -> Arch {
        match std::env::consts::ARCH {
            "x86_64" => Arch::X86_64,
            "aarch64" => Arch::Aarch64,
            other => Arch::Unsupported(other.to_string()),
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Arch::X86_64 => "x86-64",
            Arch::Aarch64 => "ARM64 (aarch64)",
            Arch::Unsupported(name) => name,
        }
    }

    pub fn release_target(&self) -> Option<&'static str> {
        match self {
            Arch::X86_64 => Some("x86_64-linux-musl"),
            Arch::Aarch64 => Some("aarch64-linux-musl"),
            Arch::Unsupported(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kernel {
    pub release: Option<String>,
    pub user_namespaces: bool,
    pub mount_namespaces: bool,
    pub network_namespaces: bool,
    pub pid_namespaces: bool,
    pub seccomp: bool,
}

impl Kernel {
    pub fn probe() -> Kernel {
        Kernel::probe_under(Path::new("/proc"))
    }

    pub fn probe_under(proc_root: &Path) -> Kernel {
        let ns = proc_root.join("self").join("ns");
        Kernel {
            release: read_trimmed(&proc_root.join("sys/kernel/osrelease")),
            user_namespaces: user_namespaces_enabled(proc_root),
            mount_namespaces: ns.join("mnt").exists(),
            network_namespaces: ns.join("net").exists(),
            pid_namespaces: ns.join("pid").exists(),
            seccomp: seccomp_present(proc_root),
        }
    }

    pub fn major(&self) -> Option<u32> {
        self.release
            .as_deref()?
            .split(['.', '-'])
            .next()?
            .parse()
            .ok()
    }

    pub fn version_supported(&self) -> bool {
        match self.major() {
            Some(5) => self.release.as_deref().and_then(|release| release.split(['.', '-']).nth(1)).and_then(|minor| minor.parse::<u32>().ok()).is_none_or(|minor| minor >= 12),
            Some(major) => major > 5,
            None => true,
        }
    }

    pub fn all_namespaces(&self) -> bool {
        self.user_namespaces
            && self.mount_namespaces
            && self.network_namespaces
            && self.pid_namespaces
    }
}

pub fn namespaces_not_read() -> Option<String> {
    namespaces_not_read_under(Path::new("/proc"))
}

pub fn namespaces_not_read_under(proc_root: &Path) -> Option<String> {
    let unread: Vec<String> = ["user", "mnt", "net", "pid"]
        .iter()
        .map(|ns| proc_root.join("self").join("ns").join(ns))
        .filter_map(|entry| match std::fs::metadata(&entry) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                Some(format!("{} could not be examined ({err})", entry.display()))
            }
            _ => None,
        })
        .collect();
    (!unread.is_empty()).then(|| unread.join("; "))
}

fn user_namespaces_enabled(proc_root: &Path) -> bool {
    if !proc_root.join("self").join("ns").join("user").exists() {
        return false;
    }
    for knob in [
        "sys/kernel/unprivileged_userns_clone",
        "sys/user/max_user_namespaces",
    ] {
        if let Some(raw) = read_trimmed(&proc_root.join(knob))
            && raw.parse::<u64>() == Ok(0)
        {
            return false;
        }
    }
    true
}

fn seccomp_present(proc_root: &Path) -> bool {
    let Ok(status) = std::fs::read_to_string(proc_root.join("self").join("status")) else {
        // SAFETY: PR_GET_SECCOMP takes no pointer argument and only reports this
        // thread's seccomp mode, or fails with EINVAL on a kernel built without it.
        return unsafe { libc::prctl(libc::PR_GET_SECCOMP) } >= 0;
    };
    status.lines().any(|line| line.starts_with("Seccomp:"))
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|raw| raw.trim().to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Survey {
    pub arch: Arch,
    pub ram_bytes: Option<u64>,
    pub free_disk_bytes: Option<u64>,
    pub cores: usize,
    pub sse42: Option<bool>,
    pub kernel: Kernel,
}

impl Survey {
    pub fn probe(data_root: &Path) -> Survey {
        Survey {
            arch: Arch::current(),
            ram_bytes: total_ram(),
            free_disk_bytes: free_disk(data_root),
            cores: std::thread::available_parallelism().map_or(1, |n| n.get()),
            sse42: sse42_supported(),
            kernel: Kernel::probe(),
        }
    }

    pub fn ram_gb(&self) -> Option<u64> {
        self.ram_bytes.map(|bytes| bytes / GB)
    }

    pub fn free_disk_gb(&self) -> Option<u64> {
        self.free_disk_bytes.map(|bytes| bytes / GB)
    }

    pub fn disk_is_short(&self) -> bool {
        self.free_disk_gb().is_some_and(|gb| gb < MINIMUM.disk_gb)
    }

    pub fn tier(&self) -> Option<Tier> {
        [POWER_USER, RECOMMENDED, MINIMUM]
            .into_iter()
            .find(|tier| self.meets(tier))
    }

    pub fn meets(&self, tier: &Tier) -> bool {
        self.ram_gb().is_some_and(|gb| gb >= tier.ram_gb)
            && self.free_disk_gb().is_some_and(|gb| gb >= tier.disk_gb)
            && self.cores >= tier.cores
    }
}

pub fn machine_ram_bytes() -> Option<u64> {
    total_ram()
}

pub fn sessions_the_machine_can_hold(ram_bytes: u64, session_mb: i64) -> u64 {
    ram_bytes / (1024 * 1024) / (session_mb.max(1) as u64)
}

pub fn concurrency_warning(max_sessions: i64, session_mb: i64, ram_bytes: Option<u64>) -> Option<String> {
    let ram = ram_bytes?;
    let holds = sessions_the_machine_can_hold(ram, session_mb);
    (max_sessions.max(0) as u64 > holds).then(|| {
        format!(
            "daemon.max_concurrent_sessions is {max_sessions}, and this machine is likely to hold \
             about {holds} at once: {}MB of RAM at {session_mb}MB a session \
             (daemon.session_memory_budget_mb). Sessions past that will run it short of \
             memory. Lower daemon.max_concurrent_sessions to {holds} or fewer, or run on a \
             machine with more memory.",
            ram / (1024 * 1024)
        )
    })
}

fn total_ram() -> Option<u64> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = meminfo.lines().find(|line| line.starts_with("MemTotal:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

fn free_disk(path: &Path) -> Option<u64> {
    let mut probe = path;
    loop {
        if probe.exists() {
            return statvfs_available(probe);
        }
        probe = probe.parent()?;
    }
}

fn statvfs_available(path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `c_path` is a valid NUL-terminated string that outlives the call,
    // and `stat` is a correctly sized, writable statvfs the call initializes.
    unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c_path.as_ptr(), &mut stat) != 0 {
            return None;
        }
        Some(stat.f_bavail as u64 * stat.f_frsize as u64)
    }
}

fn sse42_supported() -> Option<bool> {
    #[cfg(target_arch = "x86_64")]
    {
        Some(std::arch::is_x86_feature_detected!("sse4.2"))
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warn,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    pub message: String,
}

impl Finding {
    fn warn(message: impl Into<String>) -> Finding {
        Finding {
            severity: Severity::Warn,
            message: message.into(),
        }
    }

    fn info(message: impl Into<String>) -> Finding {
        Finding {
            severity: Severity::Info,
            message: message.into(),
        }
    }
}

pub const NO_SANDBOX_WARNING: &str = "Namespaces unavailable: this kernel does not allow unprivileged user namespaces, \
     so tool processes cannot run in namespaces of their own. Where the kernel offers \
     Landlock ABI 3 or newer (Linux 6.2 onward), Resolute confines them with it \
     instead; elsewhere the permission prompts, the classifier and the tool budget \
     stand in for it. `resolute setup` says whether namespaces can be enabled for \
     Resolute on this machine; then run `resolute doctor` to confirm it.";

pub fn check(survey: &Survey) -> Vec<Finding> {
    let mut findings = Vec::new();

    match &survey.arch {
        Arch::X86_64 => {}
        Arch::Aarch64 => findings.push(Finding::info(
            "ARM64 support is experimental and best-effort. It is shipped and tested, \
             but parity with x86-64 is not guaranteed.",
        )),
        Arch::Unsupported(name) => findings.push(Finding::warn(format!(
            "Architecture '{name}' is not supported. Resolute ships x86-64 and ARM64 \
             binaries only, and there is no 32-bit support."
        ))),
    }

    if survey.sse42 == Some(false) {
        findings.push(Finding::warn(
            "This CPU does not report SSE4.2. Resolute requires SSE4.2 (circa 2008+ \
             processors) on x86-64.",
        ));
    }

    match survey.ram_gb() {
        None => findings.push(Finding::warn(format!(
            "How much RAM this machine has could not be read from /proc/meminfo, so whether \
             it has the {}GB minimum Resolute recommends is not known. Installation will \
             continue.",
            MINIMUM.ram_gb
        ))),
        Some(gb) if gb < MINIMUM.ram_gb => findings.push(Finding::warn(format!(
            "This machine has {gb}GB RAM. Resolute recommends {}GB minimum. Installation \
             will continue, but performance may be degraded.",
            MINIMUM.ram_gb
        ))),
        Some(_) => {}
    }

    match survey.free_disk_gb() {
        None => findings.push(Finding::warn(format!(
            "The free disk space where Resolute keeps its data could not be read, so whether \
             it has the {}GB minimum Resolute recommends is not known. Installation will \
             continue.",
            MINIMUM.disk_gb
        ))),
        Some(gb) if gb < MINIMUM.disk_gb => findings.push(Finding::warn(format!(
            "This machine has {gb}GB free disk. Resolute recommends {}GB minimum. \
             Installation will continue, but you may run out of space.",
            MINIMUM.disk_gb
        ))),
        Some(_) => {}
    }

    if !survey.kernel.version_supported() {
        findings.push(Finding::warn(format!(
            "Kernel {} is older than 5.12. Full namespace confinement requires Linux 5.12 or newer with mount_setattr support.",
            survey.kernel.release.as_deref().unwrap_or("unknown")
        )));
    }

    if !survey.kernel.user_namespaces {
        findings.push(Finding::warn(NO_SANDBOX_WARNING));
    } else if !survey.kernel.all_namespaces() {
        let mut missing = Vec::new();
        if !survey.kernel.mount_namespaces {
            missing.push("mount");
        }
        if !survey.kernel.network_namespaces {
            missing.push("network");
        }
        if !survey.kernel.pid_namespaces {
            missing.push("PID");
        }
        findings.push(Finding::warn(format!(
            "Kernel does not support {} namespaces. The sandbox will be degraded.",
            missing.join(", ")
        )));
    }

    if !survey.kernel.seccomp {
        findings.push(Finding::warn(
            "Kernel does not support seccomp. The sandbox cannot filter syscalls.",
        ));
    }

    if let (Some(tier), Some(ram_gb), Some(disk_gb)) = (survey.tier(), survey.ram_gb(), survey.free_disk_gb()) {
        findings.push(Finding::info(format!(
            "System meets the {} tier: {ram_gb}GB RAM, {disk_gb}GB free disk, {} cores. Concurrent \
             sessions: {}.",
            tier.name,
            survey.cores,
            tier.sessions
        )));
    }

    findings
}

pub fn render(findings: &[Finding]) -> String {
    let mut out = String::new();
    for finding in findings {
        let tag = match finding.severity {
            Severity::Warn => "warning:",
            Severity::Info => "  ",
        };
        out.push_str(&format!("{tag} {}\n", finding.message));
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_session_limit_past_what_the_machine_holds_is_warned_about() {
        let gb = 1024 * 1024 * 1024;
        assert_eq!(super::sessions_the_machine_can_hold(16 * gb, 512), 32);
        assert_eq!(super::concurrency_warning(10, 512, Some(16 * gb)), None, "the defaults on 16GB were warned about");
        let said = super::concurrency_warning(500, 512, Some(4 * gb)).expect("500 sessions on 4GB was not warned about");
        assert!(said.contains("is 500") && said.contains("about 8 at once") && said.contains("Lower"), "{said}");
        assert_eq!(super::concurrency_warning(500, 512, None), None);
    }

    use super::*;

    fn kernel_ok() -> Kernel {
        Kernel {
            release: Some("6.1.0-18-amd64".to_string()),
            user_namespaces: true,
            mount_namespaces: true,
            network_namespaces: true,
            pid_namespaces: true,
            seccomp: true,
        }
    }

    fn survey(ram_gb: u64, disk_gb: u64, cores: usize) -> Survey {
        Survey {
            arch: Arch::X86_64,
            ram_bytes: Some(ram_gb * GB),
            free_disk_bytes: Some(disk_gb * GB),
            cores,
            sse42: Some(true),
            kernel: kernel_ok(),
        }
    }

    fn warnings(survey: &Survey) -> Vec<String> {
        check(survey)
            .into_iter()
            .filter(|f| f.severity == Severity::Warn)
            .map(|f| f.message)
            .collect()
    }

    #[test]
    fn tiers_come_from_the_declared_table() {
        assert_eq!((MINIMUM.ram_gb, MINIMUM.disk_gb, MINIMUM.cores), (4, 20, 1));
        assert_eq!(
            (RECOMMENDED.ram_gb, RECOMMENDED.disk_gb, RECOMMENDED.cores),
            (16, 50, 4)
        );
        assert_eq!(
            (POWER_USER.ram_gb, POWER_USER.disk_gb, POWER_USER.cores),
            (32, 100, 8)
        );
    }

    #[test]
    fn tier_is_decided_by_the_weakest_column() {
        let s = survey(64, 200, 2);
        assert_eq!(s.tier().map(|t| t.name), Some("minimum"));
    }

    #[test]
    fn each_tier_is_claimed_when_every_column_reaches_it() {
        assert_eq!(survey(4, 20, 1).tier().map(|t| t.name), Some("minimum"));
        assert_eq!(
            survey(16, 50, 4).tier().map(|t| t.name),
            Some("recommended")
        );
        assert_eq!(
            survey(32, 100, 8).tier().map(|t| t.name),
            Some("power user")
        );
    }

    #[test]
    fn below_minimum_has_no_tier() {
        assert_eq!(survey(2, 200, 8).tier(), None);
    }

    #[test]
    fn under_spec_ram_warns_and_does_not_block() {
        let warns = warnings(&survey(2, 200, 8));
        assert_eq!(
            warns,
            vec![
                "This machine has 2GB RAM. Resolute recommends 4GB minimum. Installation \
                 will continue, but performance may be degraded."
            ]
        );
    }

    #[test]
    fn under_spec_disk_warns() {
        let warns = warnings(&survey(16, 5, 4));
        assert_eq!(warns.len(), 1);
        assert!(warns[0].contains("5GB free disk"));
        assert!(warns[0].contains("20GB minimum"));
    }

    #[test]
    fn a_conforming_machine_produces_no_warnings() {
        assert!(warnings(&survey(16, 50, 4)).is_empty());
    }

    #[test]
    fn missing_user_namespaces_gives_the_declared_sandbox_warning() {
        let mut s = survey(16, 50, 4);
        s.kernel.user_namespaces = false;
        assert!(warnings(&s).contains(&NO_SANDBOX_WARNING.to_string()));
    }

    #[test]
    fn user_namespaces_outrank_the_other_namespace_warning() {
        let mut s = survey(16, 50, 4);
        s.kernel.user_namespaces = false;
        s.kernel.network_namespaces = false;
        let warns = warnings(&s);
        assert_eq!(warns, vec![NO_SANDBOX_WARNING.to_string()]);
    }

    #[test]
    fn a_partially_capable_kernel_names_the_missing_namespaces() {
        let mut s = survey(16, 50, 4);
        s.kernel.mount_namespaces = false;
        s.kernel.pid_namespaces = false;
        let warns = warnings(&s);
        assert_eq!(warns.len(), 1);
        assert!(warns[0].contains("mount, PID namespaces"));
    }

    #[test]
    fn missing_seccomp_warns() {
        let mut s = survey(16, 50, 4);
        s.kernel.seccomp = false;
        assert_eq!(warnings(&s).len(), 1);
        assert!(warnings(&s)[0].contains("seccomp"));
    }

    #[test]
    fn old_kernels_warn_and_new_ones_do_not() {
        let mut s = survey(16, 50, 4);
        s.kernel.release = Some("3.10.0-1160.el7.x86_64".to_string());
        assert!(warnings(&s)[0].contains("older than 5.12"));

        s.kernel.release = Some("4.19.0-21-amd64".to_string());
        assert!(warnings(&s)[0].contains("4.19.0-21-amd64") && warnings(&s)[0].contains("5.12"));
        s.kernel.release = Some("5.12.0-vendor".to_string());
        assert!(warnings(&s).is_empty());
    }

    #[test]
    fn an_unreadable_kernel_version_is_not_a_warning() {
        let mut s = survey(16, 50, 4);
        s.kernel.release = None;
        assert!(warnings(&s).is_empty());
    }

    #[test]
    fn kernel_major_parses_distro_release_strings() {
        let major = |release: &str| {
            Kernel {
                release: Some(release.to_string()),
                ..kernel_ok()
            }
            .major()
        };
        assert_eq!(major("6.1.0-18-amd64"), Some(6));
        assert_eq!(major("5.15.0"), Some(5));
        assert_eq!(major("4.19.0-21-amd64"), Some(4));
        assert_eq!(major("not-a-version"), None);
    }

    #[test]
    fn missing_sse42_warns_on_x86_64() {
        let mut s = survey(16, 50, 4);
        s.sse42 = Some(false);
        assert!(warnings(&s)[0].contains("SSE4.2"));
    }

    #[test]
    fn sse42_does_not_apply_off_x86_64() {
        let mut s = survey(16, 50, 4);
        s.arch = Arch::Aarch64;
        s.sse42 = None;
        assert!(warnings(&s).is_empty());
    }

    #[test]
    fn arm64_is_flagged_experimental_but_is_not_a_warning() {
        let mut s = survey(16, 50, 4);
        s.arch = Arch::Aarch64;
        s.sse42 = None;
        let findings = check(&s);
        let experimental = findings
            .iter()
            .find(|f| f.message.contains("experimental"))
            .expect("ARM64 is flagged experimental");
        assert_eq!(experimental.severity, Severity::Info);
    }

    #[test]
    fn thirty_two_bit_is_unsupported() {
        let mut s = survey(16, 50, 4);
        s.arch = Arch::Unsupported("i686".to_string());
        s.sse42 = None;
        let warns = warnings(&s);
        assert!(warns[0].contains("i686"));
        assert!(warns[0].contains("32-bit"));
    }

    #[test]
    fn release_targets_exist_only_for_shipped_architectures() {
        assert_eq!(Arch::X86_64.release_target(), Some("x86_64-linux-musl"));
        assert_eq!(Arch::Aarch64.release_target(), Some("aarch64-linux-musl"));
        assert_eq!(Arch::Unsupported("i686".into()).release_target(), None);
    }

    #[test]
    fn nothing_this_module_reports_can_block() {
        let mut s = survey(1, 1, 1);
        s.arch = Arch::Unsupported("i686".to_string());
        s.sse42 = Some(false);
        s.kernel = Kernel {
            release: Some("3.2.0".to_string()),
            user_namespaces: false,
            mount_namespaces: false,
            network_namespaces: false,
            pid_namespaces: false,
            seccomp: false,
        };
        let findings = check(&s);
        assert_eq!(findings.len(), 7);
        assert!(findings.iter().all(|f| f.severity == Severity::Warn));
    }

    #[test]
    fn render_marks_warnings_and_leaves_info_unmarked() {
        let out = render(&[Finding::warn("bad thing"), Finding::info("neutral thing")]);
        assert!(out.contains("warning: bad thing"));
        assert!(out.contains("neutral thing"));
        assert!(!out.contains("warning: neutral thing"));
    }

    fn fake_proc(name: &str) -> std::path::PathBuf {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-proc-{}-{:?}-{name}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("self/ns")).unwrap();
        std::fs::create_dir_all(root.join("sys/kernel")).unwrap();
        std::fs::create_dir_all(root.join("sys/user")).unwrap();
        std::fs::write(root.join("sys/kernel/osrelease"), "6.1.0-18-amd64\n").unwrap();
        std::fs::write(root.join("self/status"), "Name:\tsh\nSeccomp:\t0\n").unwrap();
        for ns in ["user", "mnt", "net", "pid"] {
            std::fs::write(root.join("self/ns").join(ns), "").unwrap();
        }
        root
    }

    #[test]
    fn probe_reads_a_capable_kernel() {
        let root = fake_proc("capable");
        let kernel = Kernel::probe_under(&root);
        assert_eq!(kernel.release.as_deref(), Some("6.1.0-18-amd64"));
        assert!(kernel.all_namespaces());
        assert!(kernel.seccomp);
        assert!(kernel.version_supported());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn probe_reports_user_namespaces_absent_when_the_entry_is_missing() {
        let root = fake_proc("no-userns");
        std::fs::remove_file(root.join("self/ns/user")).unwrap();
        assert!(!Kernel::probe_under(&root).user_namespaces);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_zeroed_runtime_knob_disables_user_namespaces() {
        let root = fake_proc("userns-clone-off");
        std::fs::write(root.join("sys/kernel/unprivileged_userns_clone"), "0\n").unwrap();
        assert!(!Kernel::probe_under(&root).user_namespaces);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_zero_max_user_namespaces_disables_them_too() {
        let root = fake_proc("max-userns-zero");
        std::fs::write(root.join("sys/user/max_user_namespaces"), "0\n").unwrap();
        assert!(!Kernel::probe_under(&root).user_namespaces);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_nonzero_knob_leaves_user_namespaces_enabled() {
        let root = fake_proc("max-userns-set");
        std::fs::write(root.join("sys/user/max_user_namespaces"), "15000\n").unwrap();
        std::fs::write(root.join("sys/kernel/unprivileged_userns_clone"), "1\n").unwrap();
        assert!(Kernel::probe_under(&root).user_namespaces);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_status_file_that_cannot_be_read_does_not_make_seccomp_absent() {
        let root = fake_proc("unread-status");
        std::fs::remove_file(root.join("self/status")).unwrap();
        // SAFETY: PR_GET_SECCOMP takes no pointer argument and only reports this thread's mode.
        let kernel_has_it = unsafe { libc::prctl(libc::PR_GET_SECCOMP) } >= 0;
        let said = Kernel::probe_under(&root).seccomp;
        std::fs::remove_dir_all(&root).ok();
        assert!(kernel_has_it, "the control failed: this kernel does not answer PR_GET_SECCOMP");
        assert!(said, "a status file that could not be read is taken for a kernel without seccomp");
    }

    #[test]
    fn seccomp_absent_when_status_has_no_such_line() {
        let root = fake_proc("no-seccomp");
        std::fs::write(root.join("self/status"), "Name:\tsh\n").unwrap();
        assert!(!Kernel::probe_under(&root).seccomp);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn free_disk_walks_up_to_an_existing_ancestor() {
        let missing = crate::storage::scratch::root().join("resolute-nonexistent/deeper/still");
        assert!(free_disk(&missing).is_some_and(|bytes| bytes > 0));
    }

    #[test]
    fn probing_the_host_yields_a_usable_survey() {
        let s = Survey::probe(&crate::storage::scratch::root());
        assert!(s.ram_bytes.is_some_and(|bytes| bytes > 0), "MemTotal should be readable on Linux");
        assert!(s.free_disk_bytes.is_some_and(|bytes| bytes > 0), "temp dir should report free space");
        assert!(s.cores >= 1);
    }
}

#[cfg(test)]
mod recursive_mount_kernel_floor_gate {
    #[test]
    fn namespace_confinement_requires_the_recursive_mount_api_floor() {
        for (release, supported) in [("4.19.0-21-amd64", false), ("5.10.0-35-amd64", false), ("5.12.0-vendor", true), ("6.1.0-18-amd64", true)] {
            let kernel = super::Kernel { release: Some(release.into()), user_namespaces: true, mount_namespaces: true, network_namespaces: true, pid_namespaces: true, seccomp: true };
            assert_eq!(kernel.version_supported(), supported, "kernel {release}");
        }
    }
}

use std::collections::{HashMap, HashSet};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const MIB: u64 = 1024 * 1024;
#[cfg(test)]
pub(crate) const TEST_WRITE_FLOOR: u64 = (11 * 1024 + 512) * MIB;
const INTERVAL: Duration = Duration::from_secs(2);
const RESERVE_INTERVAL: Duration = Duration::from_millis(50);
type Identity = (u64, u64);
type Snapshot = HashMap<Identity, u64>;
type Budgets = HashMap<(String, PathBuf), Arc<Budget>>;

#[derive(Clone, Copy)]
struct Limits {
    session: u64,
    reserve: u64,
    inodes: u64,
}

impl Limits {
    fn load(cwd: &Path) -> io::Result<Self> {
        let config = crate::config::held::for_the_session(cwd).map_err(|why| io::Error::other(format!("Bash disk guard cannot read configuration: {why}. The operator must repair configuration before running Bash.")))?;
        Ok(Self::of(&config))
    }

    fn of(config: &crate::config::Config) -> Self {
        let value = |key| {
            config
                .get(key)
                .or_else(|| crate::config::built_in().get(key))
                .and_then(|entry| entry.node.as_integer())
                .unwrap_or_default()
                .max(0) as u64
        };
        Self {
            session: value("limits.session_disk_mb").saturating_mul(MIB),
            reserve: value("limits.free_disk_reserve_mb").saturating_mul(MIB),
            inodes: value("limits.free_disk_reserve_inodes"),
        }
    }
}

pub(crate) fn doctor(cwd: &Path) -> Result<String, String> {
    let limits = Limits::load(cwd).map_err(|why| why.to_string())?;
    let scratch = super::spawn::scratch_base();
    let project_free = free_bytes(cwd).map_err(|why| format!("Bash project free disk cannot be measured: {why}. The operator must restore filesystem access."))?;
    let scratch_free = free_bytes(&scratch).map_err(|why| format!("Bash scratch free disk cannot be measured at {}: {why}. The operator must set TMPDIR to an existing readable and writable directory.", scratch.display()))?;
    for path in [cwd, scratch.as_path()] {
        let space = free_space(path).map_err(|why| format!("Bash free space cannot be measured: {why}. The operator must restore filesystem access."))?;
        if let Some(why) = space_refusal(space, limits, 0) {
            return Err(format!(
                "Bash disk guard at {}: {why}. The operator can free generated files with Bash rm, use read-only calls to locate them, or adjust the reserve in user configuration.",
                path.display()
            ));
        }
    }
    Ok(format!(
        "Bash project has {project_free} bytes free; scratch has {scratch_free}; reserve is {} bytes (limits.free_disk_reserve_mb) and {} inodes (limits.free_disk_reserve_inodes). Free space is sampled every 50 ms independently of budget walks. Session growth budget is {} bytes (limits.session_disk_mb; zero means not enforced). An explicit budget samples project and persistent session scratch allocation every 2 s; this is not an atomic filesystem quota.",
        limits.reserve, limits.inodes, limits.session
    ))
}

#[derive(Clone, Copy)]
struct Space {
    bytes: u64,
    inodes: u64,
}

fn space_refusal(space: Space, limits: Limits, bytes: u64) -> Option<String> {
    if space.bytes.saturating_sub(bytes) < limits.reserve {
        return Some(format!(
            "{} bytes free, {} reserved by limits.free_disk_reserve_mb",
            space.bytes, limits.reserve
        ));
    }
    if space.inodes.saturating_sub(1) < limits.inodes {
        return Some(format!(
            "{} inodes free, {} reserved by limits.free_disk_reserve_inodes",
            space.inodes, limits.inodes
        ));
    }
    None
}

fn existing_parent(path: &Path) -> io::Result<&Path> {
    let mut at = path;
    while !at.exists() {
        at = at.parent().ok_or_else(|| {
            io::Error::other("The operator must restore the filesystem path before writing.")
        })?;
    }
    Ok(at)
}

type ReservationKey = (u64, Option<PathBuf>);

fn reservations() -> &'static Mutex<HashMap<ReservationKey, (u64, u64)>> {
    static RESERVED: OnceLock<Mutex<HashMap<ReservationKey, (u64, u64)>>> = OnceLock::new();
    RESERVED.get_or_init(Default::default)
}

pub(crate) struct WriteLease {
    device: ReservationKey,
    bytes: u64,
}
impl Drop for WriteLease {
    fn drop(&mut self) {
        let mut reservations = reservations().lock().unwrap_or_else(|why| why.into_inner());
        if let Some((bytes, inodes)) = reservations.get_mut(&self.device) {
            *bytes = bytes.saturating_sub(self.bytes);
            *inodes = inodes.saturating_sub(1);
            if *bytes == 0 && *inodes == 0 {
                reservations.remove(&self.device);
            }
        }
    }
}

pub(crate) fn reserve_write(path: &Path, bytes: u64, cwd: Option<&Path>) -> io::Result<WriteLease> {
    reserve_write_while_losing_space(path, bytes, cwd, None)
}

pub(crate) fn free_bytes_near(path: &Path) -> io::Result<u64> {
    free_bytes(existing_parent(path)?)
}

pub(crate) const A_LOG_LINE_KEEPS_FREE: u64 = 1024 * MIB;

pub(crate) fn a_log_line_fits(path: &Path, bytes: u64) -> io::Result<()> {
    match free_bytes_near(path) {
        Ok(free) if free.saturating_sub(bytes) < A_LOG_LINE_KEEPS_FREE => Err(io::Error::other(format!(
            "the disk holding it has {} MiB free, under the {} MiB a log line keeps free, so the line was dropped rather than spend the last of the disk. The operator can free space on that disk so the log keeps every line",
            free / MIB,
            A_LOG_LINE_KEEPS_FREE / MIB
        ))),
        _ => Ok(()),
    }
}

pub(crate) fn reserve_write_while_losing_space(path: &Path, bytes: u64, cwd: Option<&Path>, free_at_start: Option<u64>) -> io::Result<WriteLease> {
    let limits = match crate::config::held::held_now() {
        Some((project, _)) => Limits::load(&project)?,
        None => match cwd {
            Some(project) => Limits::load(project)?,
            None => Limits::of(crate::config::built_in()),
        },
    };
    let path = existing_parent(path)?;
    let device = std::fs::metadata(path)?.dev();
    #[cfg(test)]
    let scope = RESERVATION_SCOPE.with(|scope| scope.borrow().clone());
    #[cfg(not(test))]
    let scope = None;
    let device = (device, scope);
    let mut reserved = reservations().lock().unwrap_or_else(|why| why.into_inner());
    let space = free_space(path)?;
    let active = reserved.get(&device).copied().unwrap_or_default();
    let available = Space {
        bytes: space.bytes.saturating_sub(active.0),
        inodes: space.inodes.saturating_sub(active.1),
    };
    let losing_space = free_at_start.is_none_or(|start| space.bytes < start);
    if losing_space && let Some(why) = space_refusal(available, limits, bytes) {
        return Err(io::Error::other(format!(
            "Disk reserve at {} prevents allocating {bytes} bytes: {why}. The operator can free space or adjust the reserve in user configuration.",
            path.display()
        )));
    }
    reserved.insert(
        device.clone(),
        (active.0.saturating_add(bytes), active.1.saturating_add(1)),
    );
    Ok(WriteLease { device, bytes })
}

pub(crate) fn require_write(path: &Path, bytes: u64, cwd: Option<&Path>) -> io::Result<()> {
    reserve_write(path, bytes, cwd).map(drop)
}

pub(crate) struct ReservedWrites<'a, W> {
    pub(crate) into: W,
    pub(crate) at: &'a Path,
    pub(crate) free_at_start: Option<u64>,
}

impl<W: io::Write> io::Write for ReservedWrites<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let _reserve = reserve_write_while_losing_space(self.at, bytes.len() as u64, None, self.free_at_start)?;
        self.into.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.into.flush()
    }
}

pub(crate) fn watch_external(
    cwd: &Path,
    roots: Vec<PathBuf>,
    alive: impl Fn() -> bool + Send + 'static,
    stop: impl FnMut(&str) -> bool + Send + 'static,
) -> io::Result<()> {
    let limits = Limits::load(cwd)?;
    for root in &roots {
        require_write(root, 0, Some(cwd))?;
    }
    external_watch(roots, limits, alive, stop, free_space)
}

fn external_watch(
    roots: Vec<PathBuf>,
    limits: Limits,
    alive: impl Fn() -> bool + Send + 'static,
    mut stop: impl FnMut(&str) -> bool + Send + 'static,
    probe: impl Fn(&Path) -> io::Result<Space> + Send + 'static,
) -> io::Result<()> {
    std::thread::Builder::new().name("container-disk-reserve".into()).spawn(move || {
        let mut warned = false;
        while alive() {
            let failed = roots.iter().find_map(|path| match probe(path) {
                Ok(space) => space_refusal(space, limits, 0).map(|why| format!("Container disk reserve reached at {}: {why}. The operator must remove generated files or adjust the reserve in user configuration.", path.display())),
                Err(why) => Some(format!("Container disk reserve cannot be measured: {why}. The operator must restore filesystem access.")),
            });
            if let Some(why) = failed {
                if stop(&why) { break; }
                if !warned { crate::output::tell_whoever_acted(&format!("{why} Container termination failed; the operator must stop it in their own shell.")); warned = true; }
            }
            std::thread::sleep(RESERVE_INTERVAL);
        }
    })?;
    Ok(())
}

fn budgets() -> &'static Mutex<Budgets> {
    static BUDGETS: OnceLock<Mutex<Budgets>> = OnceLock::new();
    BUDGETS.get_or_init(Default::default)
}

struct Budget {
    project: PathBuf,
    baseline: Mutex<Option<Snapshot>>,
    unmeasured: AtomicBool,
    notice_pending: AtomicBool,
    recovery_floor: Mutex<Option<Vec<(PathBuf, Space)>>>,
    scratch_roots: Mutex<HashSet<PathBuf>>,
    reserve_roots: Mutex<HashSet<PathBuf>>,
    tools: Mutex<Vec<super::kill::Tool>>,
}

fn scan(
    directory: &std::fs::File,
    held: &mut Snapshot,
    seen: &mut usize,
    depth: usize,
) -> io::Result<()> {
    if depth > 256 {
        return Err(io::Error::from_raw_os_error(libc::E2BIG));
    }
    let metadata = directory.metadata()?;
    if held
        .insert(
            (metadata.dev(), metadata.ino()),
            metadata.blocks().saturating_mul(512),
        )
        .is_some()
    {
        return Ok(());
    }
    let descriptor = format!("/proc/self/fd/{}", directory.as_raw_fd());
    for entry in std::fs::read_dir(&descriptor)? {
        let entry = entry?;
        *seen += 1;
        if *seen > 250_000 {
            return Err(io::Error::from_raw_os_error(libc::E2BIG));
        }
        let path = Path::new(&descriptor).join(entry.file_name());
        let opened = match std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)
        {
            Ok(file) => file,
            Err(why) if matches!(why.raw_os_error(), Some(libc::ENOENT | libc::ELOOP)) => continue,
            Err(why) => return Err(why),
        };
        let metadata = opened.metadata()?;
        if metadata.is_dir() {
            scan(&opened, held, seen, depth + 1)?;
        } else if metadata.is_file() {
            held.insert(
                (metadata.dev(), metadata.ino()),
                metadata.blocks().saturating_mul(512),
            );
        }
    }
    Ok(())
}

fn snapshot(root: &Path) -> io::Result<Snapshot> {
    let directory = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
        .open(root)?;
    let mut held = HashMap::new();
    scan(&directory, &mut held, &mut 0, 0)?;
    Ok(held)
}

fn open_deleted(
    project: &Path,
    scratch: &Path,
    pids: &[u32],
    project_files: &mut Snapshot,
    scratch_files: &mut Snapshot,
) -> io::Result<()> {
    for pid in pids {
        let descriptors = match std::fs::read_dir(format!("/proc/{pid}/fd")) {
            Ok(descriptors) => descriptors,
            Err(why) if matches!(why.raw_os_error(), Some(libc::ENOENT | libc::ESRCH)) => continue,
            Err(why) => return Err(why),
        };
        for descriptor in descriptors {
            let descriptor = descriptor?;
            let target = match std::fs::read_link(descriptor.path()) {
                Ok(target) => target,
                Err(why) if why.raw_os_error() == Some(libc::ENOENT) => continue,
                Err(why) => return Err(why),
            };
            if !target
                .as_os_str()
                .as_encoded_bytes()
                .ends_with(b" (deleted)")
            {
                continue;
            }
            let files = if target.starts_with(project) {
                &mut *project_files
            } else if target.starts_with(scratch) {
                &mut *scratch_files
            } else {
                continue;
            };
            let opened = match std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_PATH | libc::O_CLOEXEC)
                .open(descriptor.path())
            {
                Ok(opened) => opened,
                Err(why) if why.raw_os_error() == Some(libc::ENOENT) => continue,
                Err(why) => return Err(why),
            };
            let metadata = opened.metadata()?;
            if metadata.is_file() {
                files.insert(
                    (metadata.dev(), metadata.ino()),
                    metadata.blocks().saturating_mul(512),
                );
            }
        }
    }
    Ok(())
}

fn growth(before: &Snapshot, after: &Snapshot) -> u64 {
    after.iter().fold(0u64, |total, (identity, bytes)| {
        total.saturating_add(bytes.saturating_sub(*before.get(identity).unwrap_or(&0)))
    })
}

pub(crate) fn free_bytes(path: &Path) -> io::Result<u64> {
    Ok(free_space(path)?.bytes)
}

fn the_filesystem_it_was_on(path: &Path) -> &Path {
    path.ancestors().find(|ancestor| ancestor.exists()).unwrap_or(path)
}

#[cfg(test)]
thread_local! {
    static RESERVATION_SCOPE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) struct ReservationScope(Option<PathBuf>);

#[cfg(test)]
impl Drop for ReservationScope {
    fn drop(&mut self) { RESERVATION_SCOPE.with(|scope| scope.replace(self.0.take())); }
}

#[cfg(test)]
pub(crate) fn reservation_scope(root: &Path) -> ReservationScope {
    ReservationScope(RESERVATION_SCOPE.with(|scope| scope.replace(Some(root.to_path_buf()))))
}

#[cfg(test)]
type FreeSpaceMeasure = Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;

#[cfg(test)]
thread_local! {
    static FREE_SPACE_OF_THIS_TEST_THREAD: std::cell::RefCell<Option<FreeSpaceMeasure>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) struct FreeSpaceForThisThread {
    before: Option<FreeSpaceMeasure>,
}

#[cfg(test)]
impl Drop for FreeSpaceForThisThread {
    fn drop(&mut self) {
        FREE_SPACE_OF_THIS_TEST_THREAD.with(|held| held.replace(self.before.take()));
    }
}

#[cfg(test)]
pub(crate) fn bytes_under(path: &Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::read_dir(path).map(|entries| entries.filter_map(Result::ok).map(|entry| bytes_under(&entry.path())).sum()).unwrap_or(0),
        Ok(meta) => meta.len(),
        Err(_) => 0,
    }
}

#[cfg(test)]
pub(crate) fn free_space_for_this_thread(measure: impl Fn(&Path) -> Option<u64> + Send + Sync + 'static) -> FreeSpaceForThisThread {
    FreeSpaceForThisThread { before: FREE_SPACE_OF_THIS_TEST_THREAD.with(|held| held.replace(Some(Arc::new(measure)))) }
}

fn free_space(path: &Path) -> io::Result<Space> {
    #[cfg(test)]
    if let Some(bytes) = FREE_SPACE_OF_THIS_TEST_THREAD.with(|held| held.borrow().as_ref().and_then(|measure| measure(path))) {
        return Ok(Space { bytes, inodes: u64::MAX });
    }
    let path =
        std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).map_err(io::Error::other)?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: path is NUL terminated and stat is writable storage for the kernel result.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful statvfs initialized stat.
    let stat = unsafe { stat.assume_init() };
    Ok(Space {
        bytes: stat.f_bavail.saturating_mul(stat.f_frsize),
        inodes: if stat.f_files == 0 {
            u64::MAX
        } else {
            stat.f_favail
        },
    })
}

impl Budget {
    fn new(project: &Path) -> io::Result<Self> {
        Ok(Self {
            project: project.to_path_buf(),
            baseline: Mutex::new(None),
            unmeasured: AtomicBool::new(false),
            notice_pending: AtomicBool::new(false),
            recovery_floor: Mutex::new(None),
            scratch_roots: Mutex::new(HashSet::new()),
            reserve_roots: Mutex::new(HashSet::new()),
            tools: Mutex::new(Vec::new()),
        })
    }

    fn check(
        &self,
        scratch: &Path,
        tools: &[super::kill::Tool],
        limits: Limits,
    ) -> Result<(), String> {
        let mut all_tools = self
            .tools
            .lock()
            .unwrap_or_else(|why| why.into_inner())
            .clone();
        all_tools.extend_from_slice(tools);
        let mut scratch_roots = self
            .scratch_roots
            .lock()
            .unwrap_or_else(|why| why.into_inner())
            .clone();
        scratch_roots.insert(scratch.to_path_buf());
        self.reserve_check(scratch, limits)?;
        if limits.session == 0 || self.unmeasured.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mut baseline = self.baseline.lock().unwrap_or_else(|why| why.into_inner());
        if baseline.is_none() {
            match snapshot(&self.project) {
                Ok(files) => *baseline = Some(files),
                Err(why) if why.raw_os_error() == Some(libc::E2BIG) => {
                    self.stop_measuring();
                    return Ok(());
                }
                Err(why) => {
                    return Err(format!(
                        "Bash disk guard cannot measure the project: {why}. The operator must restore project read access or set limits.session_disk_mb to zero in user configuration."
                    ));
                }
            }
        }
        let measure = || -> io::Result<u64> {
            let mut project_files = snapshot(&self.project)?;
            let mut scratch_files = HashMap::new();
            let pids = writer_pids(all_tools.iter().map(super::kill::disk_processes_checked))?;
            for root in &scratch_roots {
                match snapshot(root) {
                    Ok(files) => scratch_files.extend(files),
                    Err(why)
                        if why.raw_os_error() == Some(libc::ENOENT)
                            && root.as_path() != scratch =>
                    {
                        continue;
                    }
                    Err(why) => return Err(why),
                }
                open_deleted(
                    &self.project,
                    root,
                    &pids,
                    &mut project_files,
                    &mut scratch_files,
                )?;
            }
            scratch_files.retain(|identity, _| !project_files.contains_key(identity));
            let project = growth(baseline.as_ref().unwrap(), &project_files);
            Ok(scratch_files
                .values()
                .fold(project, |total, bytes| total.saturating_add(*bytes)))
        };
        let total = match measure() {
            Ok(total) => total,
            Err(why) if why.raw_os_error() == Some(libc::E2BIG) => {
                return Err("Bash session disk budget cannot be measured because the tree grew past the traversal cap after this session's baseline was measured (limits.session_disk_mb). Use Bash rm to remove generated entries; read-only calls remain available. The operator can narrow the project or adjust the budget in user configuration.".into());
            }
            Err(why) => {
                return Err(format!(
                    "Bash disk guard cannot measure project and scratch: {why}. The operator must restore read access to project, scratch and /proc, or set limits.session_disk_mb to zero in user configuration."
                ));
            }
        };
        if total >= limits.session {
            return Err(format!(
                "Bash session disk budget reached: {total} bytes allocated to project growth and scratch, budget {} bytes. The operator can remove generated files or raise limits.session_disk_mb in user configuration before retrying.",
                limits.session
            ));
        }
        Ok(())
    }
    fn reserve_check(&self, scratch: &Path, limits: Limits) -> Result<(), String> {
        let mut scratch_roots = self
            .scratch_roots
            .lock()
            .unwrap_or_else(|why| why.into_inner())
            .clone();
        scratch_roots.insert(scratch.to_path_buf());
        scratch_roots.extend(
            self.reserve_roots
                .lock()
                .unwrap_or_else(|why| why.into_inner())
                .iter()
                .cloned(),
        );
        for path in std::iter::once(self.project.as_path())
            .chain(scratch_roots.iter().map(PathBuf::as_path))
        {
            if path != scratch && path != self.project.as_path() && !path.exists() {
                continue;
            }
            let measured = if path == scratch { the_filesystem_it_was_on(path) } else { path };
            let space = free_space(measured).map_err(|why| format!("Bash disk guard cannot measure free disk at {}: {why}. The operator must restore filesystem access before retrying.", path.display()))?;
            if let Some(why) = space_refusal(space, limits, 0) {
                return Err(format!(
                    "Bash disk reserve reached at {}: {why}. Run Bash rm on generated files, or read-only calls to locate them; the operator can adjust the byte or inode reserve in user configuration.",
                    path.display()
                ));
            }
        }
        Ok(())
    }
    fn stop_measuring(&self) {
        if !self.unmeasured.swap(true, Ordering::SeqCst) {
            self.notice_pending.store(true, Ordering::SeqCst);
        }
    }
    fn notice(&self) -> Option<&'static str> {
        self.notice_pending
            .swap(false, Ordering::SeqCst)
            .then_some("project too large to measure; only the free-disk reserve applies")
    }
}

fn recovery_message(reason: &str) -> String {
    format!("Recovery mode: {reason}. This call may only free space; Bash rm and read-only diagnosis require the data-root audit log to remain above its own reserve. Otherwise the operator must free data-root space outside this session and resume it.")
}

struct Control {
    budget: Arc<Budget>,
    scratch: PathBuf,
    limits: Limits,
    tools: Mutex<Vec<super::kill::Tool>>,
    stopped: AtomicBool,
    refusal: Mutex<Option<String>>,
    recovery: Option<Vec<(PathBuf, Space)>>,
    recovery_reason: Option<String>,
    recovery_notice: AtomicBool,
    recovery_exempt: bool,
}
impl Control {
    fn check(&self, allocation: bool) -> Result<(), String> {
        if self.recovery_exempt {
            return Ok(());
        }
        if let Some(before) = &self.recovery {
            for (path, space) in before {
                let free = free_space(path).map_err(|why| format!("Disk recovery measurement failed: {why}. The operator must restore filesystem access."))?;
                if free.bytes.saturating_add(4 * MIB) < space.bytes
                    || free.inodes.saturating_add(128) < space.inodes
                {
                    return Err(format!("Disk recovery stopped a writer; the operator can free space to end recovery. {}", recovery_message(self.recovery_reason.as_deref().unwrap_or("the earlier disk check could not be completed"))));
                }
            }
            return Ok(());
        }
        if allocation {
            self.budget.check(&self.scratch, &[], self.limits)
        } else {
            self.budget.reserve_check(&self.scratch, self.limits)
        }
    }
    fn refusal(&self) -> Option<String> {
        self.refusal
            .lock()
            .unwrap_or_else(|why| why.into_inner())
            .clone()
    }
    fn refuse(&self, why: String) {
        *self.refusal.lock().unwrap_or_else(|why| why.into_inner()) = Some(why);
        for tool in self
            .budget
            .tools
            .lock()
            .unwrap_or_else(|why| why.into_inner())
            .iter()
        {
            super::kill::kill_disk_processes(tool);
        }
    }
}

thread_local! {
    static CURRENT: std::cell::RefCell<Option<Arc<Control>>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn before_spawn() -> io::Result<()> {
    match CURRENT.with(|held| held.borrow().as_ref().and_then(|control| control.refusal())) {
        Some(why) => Err(io::Error::other(why)),
        None => Ok(()),
    }
}

pub(crate) fn observe(pid: u32) {
    CURRENT.with(|held| {
        if let Some(control) = held.borrow().as_ref() {
            let tool = super::kill::process_identity(pid);
            if control.refusal().is_some() {
                super::kill::kill_disk_processes(&tool);
            }
            {
                let mut tools = control
                    .budget
                    .tools
                    .lock()
                    .unwrap_or_else(|why| why.into_inner());
                tools.retain(super::kill::disk_process_is_live);
                tools.push(tool.clone());
            }
            control
                .tools
                .lock()
                .unwrap_or_else(|why| why.into_inner())
                .push(tool);
        }
    });
}

pub(crate) struct Watch {
    control: Arc<Control>,
    workers: Vec<std::thread::JoinHandle<()>>,
}
impl Watch {
    pub(crate) fn finish(&mut self) -> Option<String> {
        if self.workers.is_empty() {
            return self.control.refusal();
        }
        self.control.stopped.store(true, Ordering::SeqCst);
        let workers = std::mem::take(&mut self.workers);
        for worker in &workers {
            worker.thread().unpark();
        }
        for worker in workers {
            if worker.join().is_err() {
                self.control.refuse("Bash disk guard stopped unexpectedly. The operator must report this failure to the Resolute maintainer before retrying.".into());
            }
        }
        if self.control.refusal().is_none()
            && let Err(why) = self.control.check(true)
        {
            self.control.refuse(why);
        }
        self.control.refusal()
    }
    pub(crate) fn notice(&self) -> Option<String> {
        let mut notices = Vec::new();
        if self.control.recovery_notice.swap(false, Ordering::SeqCst) {
            notices.push(recovery_message(self.control.recovery_reason.as_deref().unwrap_or("the earlier disk check could not be completed")));
        }
        if let Some(notice) = self.control.budget.notice() {
            notices.push(notice.to_string());
        }
        (!notices.is_empty()).then(|| notices.join("; "))
    }
    pub(crate) fn refusal(&self) -> Option<String> {
        self.control.refusal()
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.finish();
    }
}

pub(crate) struct Scope {
    prior: Option<Arc<Control>>,
    watch: Option<Watch>,
}
impl Scope {
    #[cfg(test)]
    pub(crate) fn start(cwd: &Path) -> io::Result<Self> {
        Self::start_inner(cwd, false)
    }
    pub(crate) fn for_command(cwd: &Path, command: &str) -> io::Result<Self> {
        let exempt = !super::classifier::has_write_redirect(command)
            && (super::git_read::bash_read_arguments(command).is_some()
                || super::catastrophic::literal_programs(command).is_some_and(|words| {
                    !words.is_empty()
                        && words.iter().all(|program| {
                            matches!(
                                program.as_str(),
                                "ls" | "du" | "cat" | "head" | "tail" | "wc" | "pwd"
                            )
                        })
                }));
        Self::start_inner(cwd, exempt)
    }
    fn start_inner(cwd: &Path, recovery_exempt: bool) -> io::Result<Self> {
        Self::prepare(cwd, recovery_exempt).map_err(|why| io::Error::other(format!("{why} The operator must repair project, scratch and /proc access, or review limits.session_disk_mb and limits.free_disk_reserve_mb in user configuration, before retrying Bash.")))
    }
    fn prepare(cwd: &Path, recovery_exempt: bool) -> io::Result<Self> {
        let project = cwd.canonicalize()?;
        let scratch = super::netns::session_scratch()?;
        let limits = Limits::load(&project)?;
        let owner = super::kill::owner_of_this_thread()
            .0
            .unwrap_or_else(|| scratch.to_string_lossy().into_owned());
        let key = (owner, project.clone());
        let budget = {
            let mut budgets = budgets().lock().unwrap_or_else(|why| why.into_inner());
            match budgets.get(&key) {
                Some(budget) => budget.clone(),
                None => {
                    let budget = Arc::new(Budget::new(&project)?);
                    budgets.insert(key, budget.clone());
                    budget
                }
            }
        };
        for root in crate::install::tools::reserve_roots() {
            budget
                .reserve_roots
                .lock()
                .unwrap_or_else(|why| why.into_inner())
                .insert(root);
        }
        budget
            .scratch_roots
            .lock()
            .unwrap_or_else(|why| why.into_inner())
            .insert(scratch.clone());
        let recovery_reason = budget.check(&scratch, &[], limits).err();
        let recovery = if recovery_reason.is_some() {
            let mut roots = budget
                .scratch_roots
                .lock()
                .unwrap_or_else(|why| why.into_inner())
                .clone();
            roots.insert(project.clone());
            roots.extend(
                budget
                    .reserve_roots
                    .lock()
                    .unwrap_or_else(|why| why.into_inner())
                    .iter()
                    .cloned(),
            );
            roots.retain(|path| path.exists());
            let observed = roots
                .into_iter()
                .map(|path| free_space(&path).map(|free| (path, free)))
                .collect::<io::Result<Vec<_>>>()?;
            let mut floor = budget
                .recovery_floor
                .lock()
                .unwrap_or_else(|why| why.into_inner());
            let floor = floor.get_or_insert_with(|| observed.clone());
            for (path, free) in observed {
                if let Some((_, held)) = floor.iter_mut().find(|(root, _)| *root == path) {
                    held.bytes = held.bytes.max(free.bytes);
                    held.inodes = held.inodes.max(free.inodes);
                }
            }
            Some(floor.clone())
        } else {
            *budget
                .recovery_floor
                .lock()
                .unwrap_or_else(|why| why.into_inner()) = None;
            None
        };
        let recovering = recovery.is_some();
        let control = Arc::new(Control {
            budget: budget.clone(),
            scratch: scratch.clone(),
            limits,
            tools: Mutex::new(Vec::new()),
            stopped: AtomicBool::new(false),
            refusal: Mutex::new(None),
            recovery,
            recovery_reason,
            recovery_notice: AtomicBool::new(recovering),
            recovery_exempt,
        });
        let mut workers: Vec<std::thread::JoinHandle<()>> = Vec::new();
        for allocation in [false, true] {
            if allocation && limits.session == 0 {
                continue;
            }
            let watcher = control.clone();
            #[cfg(test)]
            let measure = FREE_SPACE_OF_THIS_TEST_THREAD.with(|held| held.borrow().clone());
            let worker = std::thread::Builder::new()
                .name("bash-disk-guard".into())
                .spawn(move || {
                    #[cfg(test)]
                    let _measure = FreeSpaceForThisThread { before: FREE_SPACE_OF_THIS_TEST_THREAD.with(|held| held.replace(measure)) };
                    let mut last_process_check = std::time::Instant::now();
                    loop {
                        std::thread::park_timeout(if allocation {
                            INTERVAL
                        } else {
                            RESERVE_INTERVAL
                        });
                        if watcher.stopped.load(Ordering::SeqCst) {
                            break;
                        }
                        let checked = watcher.check(allocation);
                        if let Err(why) = checked {
                            watcher.refuse(why);
                            break;
                        }
                        if last_process_check.elapsed() >= INTERVAL {
                            last_process_check = std::time::Instant::now();
                            let tools = watcher
                                .tools
                                .lock()
                                .unwrap_or_else(|why| why.into_inner())
                                .clone();
                            if !tools.is_empty()
                                && writers_have_exited(tools.iter().map(super::kill::disk_processes_checked))
                            {
                                break;
                            }
                        }
                    }
                });
            match worker {
                Ok(worker) => workers.push(worker),
                Err(why) => {
                    control.stopped.store(true, Ordering::SeqCst);
                    for worker in &workers {
                        worker.thread().unpark();
                    }
                    for worker in workers {
                        let _ = worker.join();
                    }
                    return Err(why);
                }
            }
        }
        let prior = CURRENT.with(|held| held.replace(Some(control.clone())));
        Ok(Self {
            prior,
            watch: Some(Watch { control, workers }),
        })
    }
    pub(crate) fn finish(&mut self) -> Option<String> {
        self.watch.as_mut().and_then(Watch::finish)
    }
    pub(crate) fn notice(&self) -> Option<String> {
        self.watch.as_ref().and_then(Watch::notice)
    }
    pub(crate) fn detach(&mut self) -> Option<Watch> {
        self.watch.take()
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.with(|held| held.replace(self.prior.take()));
    }
}

fn writers_have_exited(mut censuses: impl Iterator<Item = io::Result<Vec<u32>>>) -> bool {
    censuses.all(|census| census.is_ok_and(|pids| pids.is_empty()))
}

fn writer_pids(censuses: impl Iterator<Item = io::Result<Vec<u32>>>) -> io::Result<Vec<u32>> {
    Ok(censuses.collect::<io::Result<Vec<_>>>()?.into_iter().flatten().collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_write_with_no_configuration_held_keeps_the_built_in_reserve() {
        let mib = 1024 * 1024;
        let default_mb = crate::config::built_in().get("limits.free_disk_reserve_mb").and_then(|entry| entry.node.as_integer()).expect("the control failed: the built-in configuration names no free-disk reserve") as u64;
        let root = crate::storage::scratch::root().join(format!("built-in-reserve-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let measured = root.clone();
        let free = super::free_space_for_this_thread(move |path| path.starts_with(&measured).then_some(default_mb * mib + 4 * mib));
        let kept = super::reserve_write(&root.join("small"), 512 * 1024, None).map(drop);
        let refused = super::reserve_write(&root.join("large"), 8 * mib, None).map(drop);
        drop(free);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(kept.is_ok(), "the control failed: a write well inside the free space was refused: {kept:?}");
        let why = refused.expect_err("a write with no configuration held spent the built-in free-disk reserve").to_string();
        assert!(why.contains(&format!("{} reserved by limits.free_disk_reserve_mb", default_mb * mib)), "a write with no configuration held keeps a reserve other than the built-in configuration's {default_mb} MiB: {why}");
    }

    #[test]
    fn an_incomplete_census_refuses_allocation_instead_of_counting_zero() {
        let unknown = super::writer_pids([Ok(vec![7]), Err(std::io::Error::from_raw_os_error(libc::EACCES))].into_iter());
        assert!(unknown.is_err());
        assert_eq!(super::writer_pids([Ok(vec![7]),Ok(vec![8])].into_iter()).unwrap(),vec![7,8]);
        assert!(super::writer_pids([Ok(Vec::new())].into_iter()).unwrap().is_empty());
    }

    #[test]
    fn an_incomplete_empty_census_cannot_end_a_disk_watch() {
        assert!(!super::writers_have_exited([Err(std::io::Error::from_raw_os_error(libc::EACCES))].into_iter()));
        assert!(!super::writers_have_exited([Ok(vec![7])].into_iter()));
        assert!(super::writers_have_exited([Ok(Vec::new())].into_iter()));
    }

    use super::*;

    static FILLING: Mutex<()> = Mutex::new(());

    fn has_room(path: &Path, row: &str) -> bool {
        if free_bytes(path).unwrap() >= TEST_WRITE_FLOOR { return true; }
        crate::enforcement::stood_down(row, Some("the writing filesystem has fewer than 11.5 GiB free; the operator must free space before measuring"), "crates/resolute/ops/verify-sandbox-in-container.sh on a filesystem with at least 11.5 GiB free");
        false
    }

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = crate::storage::scratch::root()
                .join(format!("disk-guard-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(root.join("project")).unwrap();
            std::fs::create_dir_all(root.join("scratch")).unwrap();
            Self(root)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn does_the_external_reserve_guard_stop_only_after_a_breach() {
        let breach = Arc::new(AtomicBool::new(false));
        let running = Arc::new(AtomicBool::new(true));
        let running_watch = running.clone();
        let probe = breach.clone();
        let (send, receive) = std::sync::mpsc::channel();
        external_watch(
            vec![PathBuf::from("/")],
            Limits {
                session: 0,
                reserve: MIB,
                inodes: 100,
            },
            move || running_watch.load(Ordering::Acquire),
            move |why| {
                send.send(why.to_owned()).unwrap();
                true
            },
            move |_| {
                Ok(Space {
                    bytes: if probe.load(Ordering::Acquire) {
                        0
                    } else {
                        2 * MIB
                    },
                    inodes: 1000,
                })
            },
        )
        .unwrap();
        let control = receive.recv_timeout(Duration::from_millis(150));
        breach.store(true, Ordering::Release);
        let refusal = receive.recv_timeout(Duration::from_secs(2));
        running.store(false, Ordering::Release);
        assert!(matches!(
            control,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert!(refusal.unwrap().contains("free_disk_reserve_mb"));
    }

    #[test]
    fn does_the_recovery_statement_preserve_the_checked_cause() {
        let fixture = Fixture::new();
        let project = fixture.0.join("project");
        let (config, key) = if free_space(&project).unwrap().inodes == u64::MAX {
            ("[limits]\nfree_disk_reserve_mb=9223372036854775807\n", "free_disk_reserve_mb")
        } else {
            ("[limits]\nfree_disk_reserve_mb=1\nfree_disk_reserve_inodes=9223372036854775807\n", "free_disk_reserve_inodes")
        };
        let held = crate::config::held::hold_for_this_session(&project, crate::config::from_str_for_test(config));
        let scope = Scope::for_command(&project, "pwd").unwrap();
        let notice = scope.notice().unwrap();
        drop(scope);
        drop(held);
        assert!(notice.contains(key), "{notice}");
        for reason in ["free_disk_reserve_inodes reached", "project cannot be measured: Permission denied", "session_disk_mb reached"] {
            let text = recovery_message(reason);
            assert!(text.contains(reason), "{text}");
            assert!(!text.contains("while limits.free_disk_reserve_mb"));
        }
    }

    #[test]
    fn does_the_reserve_guard_poll_independently_of_budget_walks() {
        let _filling = FILLING.lock().unwrap_or_else(|why| why.into_inner());
        assert!(RESERVE_INTERVAL <= Duration::from_millis(100));
        assert_eq!(INTERVAL, Duration::from_secs(2));
        let fixture = Fixture::new();
        let project = fixture.0.join("project");
        if !has_room(&project, "does_the_reserve_guard_poll_independently_of_budget_walks") { return; }
        let free = 2048 * MIB;
        let measured = project.clone();
        let _free = free_space_for_this_thread(move |_| {
            let written = std::fs::read_dir(&measured).unwrap().filter_map(Result::ok)
                .filter_map(|entry| entry.metadata().ok()).map(|meta| meta.len()).sum::<u64>();
            Some(free.saturating_sub(written))
        });
        let reserve_mb = free / MIB - 256;
        let _config = crate::config::held::hold_for_this_session(
            &project,
            crate::config::from_str_for_test(&format!(
                "[limits]\nfree_disk_reserve_mb={reserve_mb}\n"
            )),
        );
        let mut scope = Scope::start(&project).unwrap();
        assert!(scope.watch.as_ref().unwrap().control.recovery.is_none(), "the writer control began in recovery");
        let began = std::time::Instant::now();
        let mut command = std::process::Command::new("sh");
        command.current_dir(&project).args(["-c", "n=0; while [ $n -lt 20 ]; do n=$((n + 1)); dd if=/dev/zero of=payload-$n bs=1048576 count=16 2>/dev/null || exit; sleep 0.01; done; sleep 30"]);
        let mut child = crate::sandbox::kill::spawn_owned(&mut command).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(4);
        let stopped = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break Some(status);
            }
            if std::time::Instant::now() >= until {
                break None;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let elapsed = began.elapsed();
        let remaining = free_bytes(&project).unwrap();
        let written = free.saturating_sub(remaining);
        if stopped.is_none() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let why = scope.finish().unwrap_or_default();
        crate::sandbox::kill::forget_child(child.id());
        drop(scope);
        drop(_config);
        drop(fixture);
        assert!(stopped.is_some(), "writer did not stop");
        assert!(elapsed < INTERVAL, "reserve polling waited for the budget interval: {elapsed:?}");
        assert!((256 * MIB..=320 * MIB).contains(&written), "writer used {written} bytes");
        assert!(why.contains("free_disk_reserve_mb"), "{why}");
        assert!(
            remaining.saturating_add(256 * MIB) >= reserve_mb * MIB,
            "reserve overshoot: {remaining}"
        );
        println!("reserve writer stopped after {written} real bytes in {elapsed:?}, with {remaining} injected bytes remaining");
    }

    #[test]
    #[ignore = "writes against real filesystem free space; measured only in the sandbox verification container"]
    fn does_the_reserve_guard_poll_on_the_real_filesystem() {
        let _filling = FILLING.lock().unwrap_or_else(|why| why.into_inner());
        assert!(RESERVE_INTERVAL <= Duration::from_millis(100));
        assert_eq!(INTERVAL, Duration::from_secs(2));
        let fixture = Fixture::new();
        let project = fixture.0.join("project");
        let free = free_bytes(&project).unwrap();
        if !has_room(&project, "does_the_reserve_guard_poll_on_the_real_filesystem") { return; }
        let reserve_mb = free / MIB - 256;
        let _config = crate::config::held::hold_for_this_session(
            &project,
            crate::config::from_str_for_test(&format!(
                "[limits]\nfree_disk_reserve_mb={reserve_mb}\n"
            )),
        );
        let mut scope = Scope::start(&project).unwrap();
        let mut command = std::process::Command::new("sh");
        command.current_dir(&project).args(["-c", "n=0; while [ $n -lt 20 ]; do n=$((n + 1)); dd if=/dev/zero of=payload-$n bs=1048576 count=16 2>/dev/null || exit; sleep 0.01; done; sleep 30"]);
        let mut child = crate::sandbox::kill::spawn_owned(&mut command).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(30);
        let stopped = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break Some(status);
            }
            if std::time::Instant::now() >= until {
                break None;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let remaining = free_bytes(&project).unwrap();
        if stopped.is_none() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let why = scope.finish().unwrap_or_default();
        crate::sandbox::kill::forget_child(child.id());
        drop(scope);
        drop(_config);
        drop(fixture);
        assert!(stopped.is_some(), "writer did not stop");
        assert!(why.contains("free_disk_reserve_mb"), "{why}");
        assert!(
            remaining.saturating_add(256 * MIB) >= reserve_mb * MIB,
            "reserve overshoot: {remaining}"
        );
        println!("reserve writer stopped with {remaining} bytes remaining");
    }

    #[test]
    fn a_reservation_scope_keeps_another_tests_lease_out_and_restores_its_own() {
        let fixture = Fixture::new();
        let project = fixture.0.join("project");
        let _config = crate::config::held::hold_for_this_session(&project, crate::config::from_str_for_test("[limits]\nfree_disk_reserve_mb=1\nfree_disk_reserve_inodes=0\n"));
        let _free = free_space_for_this_thread(|_| Some(2048 * MIB));
        let _first = reservation_scope(&fixture.0);
        let lease = reserve_write_while_losing_space(&project, u64::MAX, Some(&project), Some(0)).unwrap();
        assert!(reserve_write(&project, 1, Some(&project)).is_err(), "the control did not see its own lease");
        {
            let _second = reservation_scope(&project);
            let own = reserve_write(&project, 1, Some(&project)).unwrap();
            drop(own);
        }
        assert!(reserve_write(&project, 1, Some(&project)).is_err(), "dropping the nested scope lost the earlier reservation table");
        drop(lease);
        assert!(reserve_write(&project, 1, Some(&project)).is_ok(), "dropping a lease did not return its reservation");
    }

    #[test]
    fn does_the_reserve_guard_keep_cleanup_and_reads_available() {
        let measured = std::time::Instant::now();
        let _filling = FILLING.lock().unwrap_or_else(|why| why.into_inner());
        let fixture = Fixture::new();
        if !has_room(&fixture.0, "does_the_reserve_guard_keep_cleanup_and_reads_available") { return; }
        let project = fixture.0.join("project");
        let _reservations = reservation_scope(&fixture.0);
        let data_root = fixture.0.join("data");
        std::fs::create_dir(&data_root).unwrap();
        let _root = crate::storage::Layout::hold_for_this_thread(&data_root);
        let observed = free_bytes(&fixture.0).unwrap();
        let allocated = snapshot(&fixture.0).unwrap().values().copied().sum::<u64>();
        let root = fixture.0.clone();
        let _space = free_space_for_this_thread(move |_| {
            let now = snapshot(&root).unwrap().values().copied().sum::<u64>();
            Some(observed.saturating_add(allocated).saturating_sub(now))
        });
        std::fs::write(project.join("big"), vec![0; MIB as usize]).unwrap();
        let _config = crate::config::held::hold_for_this_session(
            &project,
            crate::config::from_str_for_test(
                "sandbox=false\n[limits]\nfree_disk_reserve_mb=9223372036854775807\n",
            ),
        );
        for command in ["rm -f big", "ls", "git --version"] {
            let run = || crate::tools::exec::run("Bash", &serde_json::json!({"command":command}), &project);
            let done = run();
            assert!(
                done.success && done.result["exit_code"] == 0,
                "result={:?}, error={:?}",
                done.result,
                done.error
            );
            assert!(
                done.result["stderr"]
                    .as_str()
                    .unwrap()
                    .contains("may only free space"),
                "result={:?}, error={:?}",
                done.result,
                done.error
            );
        }
        for (command, expected) in [
            ("ls; cat file", true),
            ("fallocate ls -l 64M", false),
            ("cat /dev/zero > big", false),
            ("ls; fallocate ls -l 64M", false),
        ] {
            let scope = Scope::for_command(&project, command).unwrap();
            assert_eq!(
                scope.watch.as_ref().unwrap().control.recovery_exempt,
                expected,
                "{command}"
            );
        }
        for command in ["fallocate ls -l 64M; sleep 5", "cat /dev/zero > big"] {
            let done =
                crate::tools::exec::run("Bash", &serde_json::json!({"command":command}), &project);
            assert!(
                done.refused
                    && done
                        .error
                        .as_deref()
                        .unwrap_or_default()
                        .contains("Disk recovery stopped"),
                "{command}: {:?}",
                done.error
            );
        }
        let clean = || crate::tools::exec::run("Bash", &serde_json::json!({"command":"rm -f big ls"}), &project);
        let cleanup = clean();
        assert!(cleanup.success && cleanup.result["exit_code"] == 0, "{:?}", cleanup.error);
        assert!(!project.join("big").exists() && !project.join("ls").exists());
        let write = crate::tools::exec::run(
            "Bash",
            &serde_json::json!({"command":"dd if=/dev/zero of=payload bs=1048576 count=16; sleep 5"}),
            &project,
        );
        assert!(
            write.refused
                && write
                    .error
                    .as_deref()
                    .unwrap_or_default()
                    .contains("free_disk_reserve_mb"),
            "result={:?}, error={:?}",
            write.result,
            write.error
        );
        eprintln!("cleanup and read controls measured their own allocation and reservation scope from {observed} bytes free in {:?}", measured.elapsed());
    }

    #[test]
    fn does_the_data_root_guard_refuse_new_allocation_below_reserve() {
        let fixture = Fixture::new();
        let project = fixture.0.join("project");
        let _held = crate::config::held::hold_for_this_session(
            &project,
            crate::config::from_str_for_test(
                "[limits]\nfree_disk_reserve_mb=9223372036854775807\n",
            ),
        );
        let why = require_write(&fixture.0, 4096, Some(&project))
            .unwrap_err()
            .to_string();
        assert!(why.contains("free_disk_reserve_mb"), "{why}");
        assert!(!fixture.0.join("payload").exists());
    }

    #[test]
    fn does_the_disk_guard_keep_a_detached_writer_in_the_watch() {
        let fixture = Fixture::new();
        if !has_room(&fixture.0, "does_the_disk_guard_keep_a_detached_writer_in_the_watch") { return; }
        let project = fixture.0.join("project");
        let session = format!("s_detached_{}", crate::session::live::new_id());
        let _owner = crate::sandbox::kill::session_processes_scoped(&session);
        let _config = crate::config::held::hold_for_this_session(
            &project,
            crate::config::from_str_for_test(
                "[limits]\nsession_disk_mb=1\nfree_disk_reserve_mb=1\n",
            ),
        );
        let mut scope = Scope::start(&project).unwrap();
        assert!(scope.watch.as_ref().unwrap().control.recovery.is_none(), "the detached-writer control started in recovery mode");
        let mut command = std::process::Command::new("sh");
        command.current_dir(&project).args(["-c", "setsid sh -c 'echo $$ > writer; while [ ! -e release ]; do sleep 0.01; done; dd if=/dev/zero of=payload bs=65536 count=32 2>/dev/null; sleep 30' </dev/null >/dev/null 2>&1 &"]);
        let mut child = crate::sandbox::kill::spawn_owned(&mut command).unwrap();
        let root = crate::sandbox::kill::process_identity(child.id());
        let _ = child.wait();
        let until = std::time::Instant::now() + Duration::from_secs(8);
        let pid = loop {
            if let Some(pid) = std::fs::read_to_string(project.join("writer"))
                .ok().and_then(|text| text.trim().parse::<u32>().ok()) {
                break pid;
            }
            assert!(std::time::Instant::now() < until, "the detached writer did not become ready");
            std::thread::sleep(Duration::from_millis(10));
        };
        let writer = crate::sandbox::kill::process_identity(pid);
        let census = crate::sandbox::kill::disk_processes_checked(&root);
        let counted = census.as_ref().is_ok_and(|pids| pids.contains(&pid));
        std::fs::write(project.join("release"), "").unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(8);
        while crate::sandbox::kill::disk_process_is_live(&writer)
            && std::time::Instant::now() < until
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let stopped = !crate::sandbox::kill::disk_process_is_live(&writer);
        let why = scope.finish().unwrap_or_default();
        crate::sandbox::kill::kill_what_a_tool_started(&writer);
        crate::sandbox::kill::forget_child(child.id());
        assert!(counted, "detached writer left the measured tree: {census:?}; refusal: {why}");
        assert!(stopped && why.contains("session_disk_mb"), "{why}");
    }

    #[test]
    fn does_the_session_budget_guard_refuse_a_new_traversal_overflow() {
        let fixture = Fixture::new();
        let project = fixture.0.join("project");
        let scratch = fixture.0.join("scratch");
        let budget = Budget::new(&project).unwrap();
        let limits = Limits {
            session: MIB,
            reserve: 1,
            inodes: 1,
        };
        assert!(budget.check(&scratch, &[], limits).is_ok());
        let mut deep = project.clone();
        for _ in 0..258 {
            deep.push("d");
            std::fs::create_dir(&deep).unwrap();
        }
        let why = budget.check(&scratch, &[], limits).unwrap_err();
        assert!(why.contains("session_disk_mb") && why.contains("after this session's baseline") && !why.contains("this session grew"), "{why}");
        assert!(!budget.unmeasured.load(Ordering::SeqCst));
    }

    #[test]
    fn does_the_inode_guard_refuse_empty_file_exhaustion() {
        let limits = Limits {
            session: 0,
            reserve: MIB,
            inodes: 100,
        };
        assert!(
            space_refusal(
                Space {
                    bytes: 8 * MIB,
                    inodes: 101
                },
                limits,
                0
            )
            .is_none()
        );
        let why = space_refusal(
            Space {
                bytes: 8 * MIB,
                inodes: 99,
            },
            limits,
            0,
        )
        .unwrap();
        assert!(why.contains("free_disk_reserve_inodes"), "{why}");
    }

    #[test]
    fn does_the_default_disk_guard_skip_project_measurement() {
        let fixture = Fixture::new();
        let project = fixture.0.join("project");
        let _config = crate::config::held::hold_for_this_session(
            &project,
            crate::config::from_str_for_test(""),
        );
        let limits = Limits::load(&project).unwrap();
        assert_eq!(limits.session, 0);
        assert_eq!(INTERVAL, Duration::from_secs(2));
        let budget = Budget::new(&project).unwrap();
        assert!(
            budget
                .check(
                    &fixture.0.join("scratch"),
                    &[],
                    Limits {
                        reserve: 1,
                        inodes: 1,
                        ..limits
                    }
                )
                .is_ok()
        );
        assert!(budget.baseline.lock().unwrap().is_none());
        assert!(
            budget
                .check(
                    &fixture.0.join("scratch"),
                    &[],
                    Limits {
                        reserve: u64::MAX,
                        inodes: 1,
                        ..limits
                    }
                )
                .is_err()
        );
    }

    #[test]
    fn does_the_doctor_guard_report_project_and_scratch_space() {
        let fixture = Fixture::new();
        let project = fixture.0.join("project");
        let _config = crate::config::held::hold_for_this_session(
            &project,
            crate::config::from_str_for_test(
                "[limits]\nsession_disk_mb=2\nfree_disk_reserve_mb=1\n",
            ),
        );
        let detail = doctor(&project).unwrap();
        for phrase in [
            "project",
            "scratch",
            "session_disk_mb",
            "free_disk_reserve_mb",
            "2097152",
            "1048576",
        ] {
            assert!(detail.contains(phrase), "{detail}");
        }
    }

    #[test]
    fn does_the_session_disk_guard_count_many_files_across_calls() {
        let fixture = Fixture::new();
        if !has_room(&fixture.0, "does_the_session_disk_guard_count_many_files_across_calls") { return; }
        let project = fixture.0.join("project");
        let scratch = fixture.0.join("scratch");
        std::fs::write(project.join("existing"), vec![0; 2 * MIB as usize]).unwrap();
        let budget = Budget::new(&project).unwrap();
        let limits = Limits {
            session: 2 * MIB,
            reserve: 1,
            inodes: 1,
        };
        assert!(budget.check(&scratch, &[], limits).is_ok());
        std::fs::write(project.join("first"), vec![0; MIB as usize]).unwrap();
        assert!(budget.check(&scratch, &[], limits).is_ok());
        std::fs::write(scratch.join("second"), vec![0; MIB as usize]).unwrap();
        let refusal = budget.check(&scratch, &[], limits).unwrap_err();
        assert!(
            refusal.contains("session_disk_mb") && refusal.contains("2097152"),
            "{refusal}"
        );
        std::fs::remove_file(scratch.join("second")).unwrap();
        assert!(budget.check(&scratch, &[], limits).is_ok());
        std::os::unix::fs::symlink(&fixture.0, project.join("loop")).unwrap();
        assert!(budget.check(&scratch, &[], limits).is_ok());
    }

    #[test]
    fn does_the_session_disk_guard_sum_concurrent_scratch_roots() {
        let fixture = Fixture::new();
        if !has_room(&fixture.0, "does_the_session_disk_guard_sum_concurrent_scratch_roots") { return; }
        let project = fixture.0.join("project");
        let scratch = fixture.0.join("scratch");
        let other = fixture.0.join("parallel-scratch");
        std::fs::create_dir(&other).unwrap();
        let budget = Budget::new(&project).unwrap();
        budget.scratch_roots.lock().unwrap().insert(other.clone());
        std::fs::write(scratch.join("first"), vec![0; MIB as usize]).unwrap();
        std::fs::write(other.join("second"), vec![0; MIB as usize]).unwrap();
        let refusal = budget
            .check(
                &scratch,
                &[],
                Limits {
                    session: 2 * MIB,
                    reserve: 1,
                    inodes: 1,
                },
            )
            .unwrap_err();
        assert!(refusal.contains("session_disk_mb"), "{refusal}");
    }

    #[test]
    fn does_the_disk_guard_refuse_below_the_free_space_reserve() {
        let fixture = Fixture::new();
        let budget = Budget::new(&fixture.0.join("project")).unwrap();
        let limits = Limits {
            session: 0,
            reserve: u64::MAX,
            inodes: 1,
        };
        let refusal = budget
            .check(&fixture.0.join("scratch"), &[], limits)
            .unwrap_err();
        assert!(
            refusal.contains("free_disk_reserve_mb") && refusal.contains("operator"),
            "{refusal}"
        );
        assert!(free_bytes(&fixture.0).unwrap() > 0);
    }

    #[test]
    fn does_the_disk_guard_ignore_links_and_count_hardlinks_once() {
        let fixture = Fixture::new();
        if !has_room(&fixture.0, "does_the_disk_guard_ignore_links_and_count_hardlinks_once") { return; }
        let project = fixture.0.join("project");
        let before = snapshot(&project).unwrap();
        std::fs::write(project.join("payload"), vec![0; MIB as usize]).unwrap();
        std::fs::hard_link(project.join("payload"), project.join("same")).unwrap();
        std::os::unix::fs::symlink(&fixture.0, project.join("loop")).unwrap();
        let after = snapshot(&project).unwrap();
        let growth = growth(&before, &after);
        assert!((MIB..2 * MIB).contains(&growth), "{growth}");
    }

    #[test]
    fn does_the_disk_guard_count_an_open_file_after_unlink() {
        let fixture = Fixture::new();
        if !has_room(&fixture.0, "does_the_disk_guard_count_an_open_file_after_unlink") { return; }
        let project = fixture.0.join("project");
        let scratch = fixture.0.join("scratch");
        let budget = Budget::new(&project).unwrap();
        assert!(
            budget
                .check(
                    &scratch,
                    &[],
                    Limits {
                        session: MIB,
                        reserve: 1,
                        inodes: 1
                    }
                )
                .is_ok()
        );
        let path = project.join("unlinked");
        let mut file = std::fs::File::create(&path).unwrap();
        std::io::Write::write_all(&mut file, &vec![0; 2 * MIB as usize]).unwrap();
        std::fs::remove_file(&path).unwrap();
        let mut project_files = snapshot(&project).unwrap();
        let mut scratch_files = snapshot(&scratch).unwrap();
        open_deleted(
            &project,
            &scratch,
            &[std::process::id()],
            &mut project_files,
            &mut scratch_files,
        )
        .unwrap();
        assert!(
            growth(
                budget.baseline.lock().unwrap().as_ref().unwrap(),
                &project_files
            ) >= 2 * MIB
        );
        drop(file);
        assert!(
            budget
                .check(
                    &scratch,
                    &[],
                    Limits {
                        session: MIB,
                        reserve: 1,
                        inodes: 1
                    }
                )
                .is_ok()
        );
    }

    #[test]
    fn does_the_running_disk_guard_stop_the_writer_without_a_poll() {
        let fixture = Fixture::new();
        if !has_room(&fixture.0, "does_the_running_disk_guard_stop_the_writer_without_a_poll") { return; }
        let project = fixture.0.join("project");
        let _config = crate::config::held::hold_for_this_session(
            &project,
            crate::config::from_str_for_test(
                "[limits]\nsession_disk_mb=1\nfree_disk_reserve_mb=1\n",
            ),
        );
        let mut scope = Scope::start(&project).unwrap();
        let mut command = std::process::Command::new("sh");
        command.current_dir(&project).args(["-c", "dd if=/dev/zero of=payload bs=65536 count=32 2>/dev/null; exec 3<>payload; rm payload; sleep 30"]);
        let mut child = crate::sandbox::kill::spawn_owned(&mut command).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(8);
        let stopped = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break Some(status);
            }
            if std::time::Instant::now() >= until {
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        if stopped.is_none() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let refusal = scope.finish().unwrap_or_default();
        assert!(
            stopped.is_some(),
            "the writer was left alive without a Process poll"
        );
        assert!(refusal.contains("session_disk_mb"), "{refusal}");
        crate::sandbox::kill::forget_child(child.id());
    }
}

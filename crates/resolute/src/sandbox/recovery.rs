use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::sync::{Mutex, OnceLock};
use serde_json::{Value, json};

const MARKER: &str = "RESOLUTE_TOOL_LIFETIME";
#[derive(Default)]
struct Lifetimes {
    roots: std::collections::HashSet<PathBuf>,
    groups: std::collections::HashMap<PathBuf, PathBuf>,
    processes: Vec<Completion>,
}

struct Completion {
    path: PathBuf,
    process: Identity,
    marker: String,
}

fn lifetimes() -> &'static Mutex<Lifetimes> {
    static HELD: OnceLock<Mutex<Lifetimes>> = OnceLock::new();
    HELD.get_or_init(Default::default)
}

fn root_for_this_worker() -> Option<PathBuf> {
    let root = crate::storage::Layout::held_by_this_process()?.root().join("tool-lifetimes");
    lifetimes().lock().unwrap_or_else(|why| why.into_inner()).roots.contains(&root).then_some(root)
}

pub(crate) fn finished_cgroup(path: &Path) {
    let mut held = lifetimes().lock().unwrap_or_else(|why| why.into_inner());
    if let Some(record) = held.groups.get(path) {
        let removed = match std::fs::remove_file(record) {
            Ok(()) => true,
            Err(why) => why.kind() == io::ErrorKind::NotFound,
        };
        if removed { held.groups.remove(path); }
    }
}

pub(crate) fn retire_finished_processes() {
    let mut held = lifetimes().lock().unwrap_or_else(|why| why.into_inner());
    let candidates: std::collections::HashSet<_> = held.processes.iter()
        .filter(|completion| process_has_ended(completion.process))
        .map(|completion| completion.marker.clone()).collect();
    let Ok(observed) = marker_processes(&candidates) else { return; };
    held.processes.retain(|completion| {
        if !candidates.contains(&completion.marker) || observed.get(&completion.marker).is_some_and(|processes| !processes.is_empty()) { return true; }
        match std::fs::remove_file(&completion.path) {
            Ok(()) => false,
            Err(why) => why.kind() != io::ErrorKind::NotFound,
        }
    });
}

fn process_has_ended(process: Identity) -> bool {
    match identity(process.pid) {
        Ok((actual, exited)) => actual != process || exited,
        Err(why) => why.kind() == io::ErrorKind::NotFound,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    pid: u32,
    started: u64,
}

struct Group {
    path: PathBuf,
    device: u64,
    inode: u64,
}

struct Record {
    owner: Identity,
    boot: String,
    namespace: u64,
    process: Option<Identity>,
    marker: Option<String>,
    group: Option<Group>,
    command: String,
}

pub(crate) struct Launch {
    path: PathBuf,
    record: Record,
}

fn identity(pid: u32) -> io::Result<(Identity, bool)> {
    let raw = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let (_, rest) = raw.rsplit_once(") ").ok_or_else(|| io::Error::other("the process identity has no stat fields. The operator should restore a valid /proc mount and retry tool recovery."))?;
    let fields: Vec<_> = rest.split_whitespace().collect();
    let started = fields.get(19).and_then(|field| field.parse().ok()).ok_or_else(|| io::Error::other("the process start time cannot be read. The operator should restore a valid /proc mount and retry tool recovery."))?;
    Ok((Identity { pid, started }, matches!(fields.first(), Some(&"Z" | &"X"))))
}

fn boot() -> io::Result<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").map(|value| value.trim().to_string())
}

fn current_record() -> io::Result<Record> {
    Ok(Record {
        owner: identity(std::process::id())?.0,
        boot: boot()?,
        namespace: std::fs::metadata("/proc/self/ns/pid")?.ino(),
        process: None,
        marker: None,
        group: None,
        command: String::new(),
    })
}

fn persist(path: &Path, record: &Record) -> io::Result<()> {
    let identity = |process: Identity| json!({"pid":process.pid, "started":process.started});
    let value = json!({
        "owner":identity(record.owner), "boot":record.boot, "namespace":record.namespace,
        "process":record.process.map(identity), "marker":record.marker,
        "group":record.group.as_ref().map(|group| json!({"path":group.path, "device":group.device, "inode":group.inode})),
        "command":record.command,
    });
    let bytes = serde_json::to_vec(&value).map_err(io::Error::other)?;
    crate::storage::atomic::write_replace(path, &bytes, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data)
}

pub(crate) fn begin(command: &mut std::process::Command) -> io::Result<Option<Launch>> {
    let Some(root) = root_for_this_worker() else { return Ok(None); };
    let marker = super::kill::new_process_marker()?;
    let path = root.join(format!("{marker}.json"));
    let mut record = current_record()?;
    record.marker = Some(marker.clone());
    record.command = command.get_program().to_string_lossy().into_owned();
    persist(&path, &record)?;
    command.env(MARKER, marker);
    Ok(Some(Launch { path, record }))
}

impl Launch {
    pub(crate) fn started(&mut self, pid: u32) -> io::Result<()> {
        let process = identity(pid)?.0;
        self.record.process = Some(process);
        persist(&self.path, &self.record)?;
        lifetimes().lock().unwrap_or_else(|why| why.into_inner()).processes.push(Completion {
            path: self.path.clone(), process, marker: self.record.marker.clone().unwrap(),
        });
        Ok(())
    }
}

pub(crate) fn record_cgroup(path: &Path) -> io::Result<()> {
    let Some(root) = root_for_this_worker() else { return Ok(()); };
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() { return Err(io::Error::other("the tool cgroup is not a directory. The operator should run `resolute doctor` and repair the delegated cgroup directory before retrying.")); }
    let mut record = current_record()?;
    record.group = Some(Group { path: std::fs::canonicalize(path)?, device: metadata.dev(), inode: metadata.ino() });
    record.command = "tool cgroup".into();
    let destination = root.join(format!("{}.json", super::kill::new_process_marker()?));
    persist(&destination, &record)?;
    lifetimes().lock().unwrap_or_else(|why| why.into_inner()).groups.insert(path.to_path_buf(), destination);
    Ok(())
}

pub(crate) fn start(layout: &crate::storage::Layout) -> io::Result<Vec<String>> {
    let root = layout.root().join("tool-lifetimes");
    let in_the_way = |err| crate::storage::obstacle::with_its_repair(&root, err);
    std::fs::create_dir_all(&root).map_err(in_the_way)?;
    let metadata = std::fs::symlink_metadata(&root).map_err(in_the_way)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() { return Err(io::Error::other("Tool recovery refused: tool-lifetimes is not a directory owned here. The operator should restore the tool-lifetimes directory under the configured data home with ownership and permissions for the daemon account.")); }
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).map_err(in_the_way)?;
    let notices = sweep(&root).map_err(in_the_way)?;
    lifetimes().lock().unwrap_or_else(|why| why.into_inner()).roots.insert(root);
    Ok(notices)
}

pub(crate) fn unreadable_records(layout: &crate::storage::Layout) -> io::Result<Vec<(PathBuf, String)>> {
    let listing = match std::fs::read_dir(layout.root().join("tool-lifetimes")) {
        Ok(listing) => listing,
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(why) => return Err(why),
    };
    let mut unreadable = Vec::new();
    for entry in listing {
        let path = entry?.path();
        if path.extension() != Some(std::ffi::OsStr::new("json")) { continue; }
        if let Err(why) = read_record(&path) { unreadable.push((path, why.to_string())); }
    }
    unreadable.sort();
    Ok(unreadable)
}

pub(crate) fn registered_process_roots() -> io::Result<Vec<(u32, u64)>> {
    let layout = crate::storage::Layout::held_by_this_process().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "this process was handed no data root, so the tool-lifetimes directory it would read is not known"))?;
    let listing = match std::fs::read_dir(layout.root().join("tool-lifetimes")) {
        Ok(entries) => entries,
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(why) => return Err(why),
    };
    registered_roots_from(listing.map(|entry| entry.map(|entry| entry.path())), &boot()?, std::fs::metadata("/proc/self/ns/pid")?.ino())
}

fn registered_roots_from(
    listing: impl Iterator<Item = io::Result<PathBuf>>,
    boot: &str,
    namespace: u64,
) -> io::Result<Vec<(u32, u64)>> {
    let mut roots = Vec::new();
    for path in listing {
        let path = path?;
        if path.extension() != Some(std::ffi::OsStr::new("json")) { continue; }
        let record = match read_record(&path) {
            Ok(record) => record,
            Err(why) if why.kind() == io::ErrorKind::NotFound => continue,
            Err(why) => return Err(why),
        };
        if record.boot == boot && record.namespace == namespace
            && let Some(process) = record.process
            && !process_has_ended(process) {
            roots.push((process.pid, process.started));
        }
    }
    Ok(roots)
}

fn read_record(path: &Path) -> io::Result<Record> {
    let mut file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    if !file.metadata()?.is_file() { return Err(io::Error::other("the recovery record is not a regular file. The operator should inspect the recorded tools and move the invalid recovery record aside after stopping them.")); }
    let mut bytes = Vec::new();
    (&mut file).take(65537).read_to_end(&mut bytes)?;
    if bytes.len() > 65536 { return Err(io::Error::other("the recovery record is too large. The operator should inspect the recorded tools and move the invalid recovery record aside after stopping them.")); }
    let value: Value = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    let parse_identity = |value: &Value| -> Option<Identity> {
        Some(Identity { pid: u32::try_from(value["pid"].as_u64()?).ok().filter(|pid| *pid > 0)?, started: value["started"].as_u64()? })
    };
    let parsed = || -> Option<Record> {
        Some(Record {
            owner: parse_identity(value.get("owner")?)?,
            boot: value.get("boot")?.as_str()?.to_string(),
            namespace: value.get("namespace")?.as_u64()?,
            process: match value.get("process")? { Value::Null => None, value => Some(parse_identity(value)?) },
            marker: match value.get("marker")? { Value::Null => None, value => Some(value.as_str()?.to_string()) },
            group: match value.get("group")? {
                Value::Null => None,
                value => Some(Group { path: PathBuf::from(value.get("path")?.as_str()?), device: value.get("device")?.as_u64()?, inode: value.get("inode")?.as_u64()? }),
            },
            command: value.get("command")?.as_str()?.to_string(),
        })
    };
    parsed().ok_or_else(|| io::Error::other("the recovery record has invalid lifetime fields. The operator should inspect the recorded tools and move the invalid recovery record aside after stopping them."))
}

fn marker_processes(markers: &std::collections::HashSet<String>) -> io::Result<std::collections::HashMap<String, Vec<Identity>>> {
    let prefix = format!("{MARKER}=");
    let mut found = std::collections::HashMap::<String, Vec<Identity>>::new();
    if markers.is_empty() { return Ok(found); }
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse().ok()) else { continue; };
        let Ok((before, false)) = identity(pid) else { continue; };
        let environment = match std::fs::read(entry.path().join("environ")) {
            Ok(environment) => environment,
            Err(why) if matches!(why.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied) => continue,
            Err(why) => return Err(why),
        };
        for marker in environment.split(|byte| *byte == 0).filter_map(|word| std::str::from_utf8(word).ok()).filter_map(|word| word.strip_prefix(&prefix)) {
            if markers.contains(marker) && identity(pid).is_ok_and(|(after, exited)| after == before && !exited) {
                found.entry(marker.to_string()).or_default().push(before);
            }
        }
    }
    Ok(found)
}

fn stop(process: Identity, command: &str, notices: &mut Vec<String>) -> bool {
    match identity(process.pid) {
        Ok((actual, exited)) if actual != process || exited => return true,
        Ok(_) => {},
        Err(why) if why.kind() == io::ErrorKind::NotFound => return true,
        Err(why) => {
            notices.push(format!("Recorded tool pid {}, `{command}` could not have its lifetime checked: {why}. It was not signaled and its record was kept.", process.pid));
            return false;
        }
    }
    match super::kill::stop_observed_for_recovery(process.pid, process.started) {
        Ok(false) => true,
        Ok(true) => {
            notices.push(format!("A tool the stopped daemon was running (pid {}, `{command}`) was still running; it was stopped.", process.pid));
            true
        }
        Err(why) => {
            notices.push(format!("A tool the stopped daemon was running (pid {}, `{command}`) is still running and could not be stopped: {why}. The operator must stop this recorded tool.", process.pid));
            false
        }
    }
}

fn same_group(group: &Group) -> bool {
    std::fs::symlink_metadata(&group.path).is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink() && metadata.dev() == group.device && metadata.ino() == group.inode)
}

fn group_members(directory: &std::fs::File) -> io::Result<String> {
    use std::os::fd::{AsRawFd, FromRawFd};
    // SAFETY: openat uses a held directory descriptor and a static NUL-terminated filename.
    let raw = unsafe { libc::openat(directory.as_raw_fd(), c"cgroup.procs".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW) };
    if raw < 0 { return Err(io::Error::last_os_error()); }
    // SAFETY: successful openat returned a new descriptor owned by this File.
    let file = unsafe { std::fs::File::from_raw_fd(raw) };
    let mut members = String::new();
    file.take(1024 * 1024 + 1).read_to_string(&mut members)?;
    if members.len() > 1024 * 1024 { return Err(io::Error::other("the tool cgroup membership list exceeds its recovery bound; it was not signaled. The operator should inspect and stop the recorded cgroup tools before retrying recovery.")); }
    Ok(members)
}

fn sweep_group(group: &Group, owner: Identity, notices: &mut Vec<String>) -> io::Result<bool> {
    if matches!(std::fs::symlink_metadata(&group.path), Err(why) if why.kind() == io::ErrorKind::NotFound) { return Ok(true); }
    let Some(delegation) = super::cgroup::delegation() else {
        notices.push(format!("Recorded tool cgroup {} could not be swept: this host delegates no cgroup. Nothing was signaled by its name.", group.path.display()));
        return Ok(false);
    };
    let root = std::fs::canonicalize(&delegation.root)?;
    if group.path.parent() != Some(root.as_path()) || !same_group(group) {
        notices.push(format!("Recorded tool cgroup {} no longer has its recorded directory identity; it was left alone.", group.path.display()));
        return Ok(true);
    }
    let prefix = format!("resolute-{}-{}-", owner.pid, owner.started);
    if !group.path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&prefix)) {
        return Err(io::Error::other("the cgroup name does not match its recorded daemon lifetime. The operator should inspect the recorded cgroup and move the invalid recovery record aside after stopping its tools."));
    }
    let directory = crate::tools::beneath::directory_beneath(&root, &group.path)?;
    let held = directory.metadata()?;
    if held.dev() != group.device || held.ino() != group.inode { return Err(io::Error::other("the cgroup directory changed before its identity could be held. The operator should stop other writers to the delegated cgroup directory and retry recovery.")); }
    let raw = group_members(&directory)?;
    let mut stopped = true;
    for pid in raw.split_whitespace() {
        let pid = pid.parse::<u32>().map_err(io::Error::other)?;
        if let Ok((process, false)) = identity(pid) {
            let current = group_members(&directory)?;
            if same_group(group) && current.split_whitespace().any(|member| member == pid.to_string()) {
                stopped &= stop(process, "tool cgroup", notices);
            }
        }
    }
    let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while same_group(group) && group_members(&directory)?.split_whitespace().next().is_some() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if same_group(group) {
        match std::fs::remove_dir(&group.path) {
            Ok(()) => notices.push(format!("Removed the empty recorded tool cgroup {}.", group.path.display())),
            Err(why) => { notices.push(format!("Recorded tool cgroup {} remains and could not be removed: {why}.", group.path.display())); stopped = false; }
        }
    }
    Ok(stopped)
}

fn sweep(root: &Path) -> io::Result<Vec<String>> {
    let current_boot = boot()?;
    let mut notices = Vec::new();
    let mut pending = Vec::new();
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension() != Some(std::ffi::OsStr::new("json")) { continue; }
        let record = match read_record(&path) {
            Ok(record) => record,
            Err(why) => { notices.push(format!("Tool recovery record {} could not be read: {why}. Its processes were not signaled, and the record is kept and named at every start until it is set aside. Stop any tool it may still run, then set it aside with `{}`.", path.display(), crate::storage::set_aside_step(&path))); continue; }
        };
        if record.boot != current_boot {
            std::fs::remove_file(&path)?;
            continue;
        }
        if record.namespace != std::fs::metadata("/proc/self/ns/pid")?.ino() {
            notices.push(format!("Tool recovery record {} belongs to another PID namespace; its numeric process ids were not signaled. The operator must recover those tools from that namespace.", path.display()));
            continue;
        }
        match identity(record.owner.pid) {
            Ok((owner, false)) if owner == record.owner => continue,
            Ok(_) => {},
            Err(why) if why.kind() == io::ErrorKind::NotFound => {},
            Err(why) => { notices.push(format!("Tool recovery could not establish whether recorded daemon pid {} has ended: {why}. Its processes were left alone.", record.owner.pid)); continue; }
        }
        if record.marker.as_ref().is_some_and(|marker| marker.len() != 64 || !marker.bytes().all(|byte| byte.is_ascii_hexdigit())) {
            notices.push(format!("Tool recovery record {} has an invalid lifetime marker; it was left alone.", path.display()));
            continue;
        }
        pending.push((path, record));
    }
    let markers = pending.iter().filter_map(|(_, record)| record.marker.clone()).collect();
    let mut observed = marker_processes(&markers)?;
    for (path, record) in pending {
        let mut stopped = true;
        let mut processes = record.marker.as_ref().and_then(|marker| observed.remove(marker)).unwrap_or_default();
        if let Some(process) = record.process { processes.push(process); }
        processes.sort_by_key(|process| (process.pid, process.started));
        processes.dedup();
        for process in processes { stopped &= stop(process, &record.command, &mut notices); }
        if let Some(group) = &record.group {
            match sweep_group(group, record.owner, &mut notices) {
                Ok(done) => stopped &= done,
                Err(why) => { notices.push(format!("Recorded tool cgroup {} could not be swept: {why}. Its record was kept.", group.path.display())); stopped = false; }
            }
        }
        if stopped { std::fs::remove_file(path)?; }
    }
    Ok(notices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ancestry_consumer_recognizes_a_registered_live_root() {
        let home = RecoveryRoot(root("ancestry-live"));
        let directory = home.0.join("tool-lifetimes");
        std::fs::create_dir(&directory).unwrap();
        let mut record = current_record().unwrap();
        let process = identity(std::process::id()).unwrap().0;
        record.process = Some(process);
        persist(&directory.join("live.json"), &record).unwrap();
        let registry = crate::daemon::registry::Registry::new(&home.0, crate::daemon::perm::Broker::new());
        let _scope = crate::daemon::registry::WorkerRegistry::enter(registry);
        assert!(registered_process_roots().unwrap().contains(&(process.pid, process.started)));
        assert_eq!(super::super::kill::inside_a_tool_tree(), Ok(true));
        eprintln!("ancestry consumer measured: registered current process recognized as a tool root");
    }

    #[test]
    fn a_retired_record_during_the_ancestry_census_preserves_live_roots() {
        let home = RecoveryRoot(root("ancestry-retired"));
        let gone = home.0.join("a-retired.json");
        let live = home.0.join("z-live.json");
        let mut record = current_record().unwrap();
        let process = identity(std::process::id()).unwrap().0;
        record.process = Some(process);
        persist(&gone, &record).unwrap();
        persist(&live, &record).unwrap();
        let entries = std::fs::read_dir(&home.0).unwrap().map(|entry| entry.map(|entry| entry.path())).collect::<Vec<_>>();
        assert_eq!(registered_roots_from(entries.into_iter(), &record.boot, record.namespace).unwrap().len(), 2);
        let entries = std::fs::read_dir(&home.0).unwrap().map(|entry| entry.map(|entry| entry.path())).collect::<Vec<_>>();
        std::fs::remove_file(&gone).unwrap();
        let roots = registered_roots_from(entries.into_iter(), &record.boot, record.namespace).unwrap();
        assert_eq!(roots, vec![(process.pid, process.started)]);
        std::fs::write(&gone, "invalid").unwrap();
        assert!(registered_roots_from(vec![Ok(gone.clone()), Ok(live.clone())].into_iter(), &record.boot, record.namespace).is_err());
        std::fs::set_permissions(&gone, std::fs::Permissions::from_mode(0o0)).unwrap();
        let denied = registered_roots_from(vec![Ok(gone.clone()), Ok(live.clone())].into_iter(), &record.boot, record.namespace);
        std::fs::set_permissions(&gone, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(denied.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert!(registered_roots_from(vec![Err(io::Error::from(io::ErrorKind::PermissionDenied)), Ok(live)].into_iter(), &record.boot, record.namespace).is_err());
        eprintln!("ancestry census measured: two live records, retired entry skipped, surviving root retained, malformed record and unreadable listing refused");
    }

    #[test]
    fn a_regular_file_where_tool_lifetimes_belongs_is_named_with_what_to_do() {
        let root = crate::storage::scratch::root().join(format!("recovery-in-the-way-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("tool-lifetimes"), "x").unwrap();
        let refused = start(&crate::storage::Layout::at(&root)).map_err(|err| err.to_string());
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            refused.as_ref().is_err_and(|why| why.contains("tool-lifetimes") && why.contains("move it aside")),
            "a daemon start that meets a file in place of tool-lifetimes says only the operating system's words: {refused:?}"
        );
    }

    struct RecoveryRoot(PathBuf);

    impl Drop for RecoveryRoot {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    fn root(tag: &str) -> PathBuf {
        let path = crate::storage::scratch::root().join(format!("tool-recovery-{tag}-{}", super::super::kill::new_process_marker().unwrap()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn a_reaped_root_keeps_recovery_until_its_descendants_finish() {
        let home = root("surviving-descendant");
        let layout = crate::storage::Layout::at(&home);
        start(&layout).unwrap();
        let registry = crate::daemon::registry::Registry::new(&home, crate::daemon::perm::Broker::new());
        let _scope = crate::daemon::registry::WorkerRegistry::enter(registry);
        let owner = format!("descendant-{}", super::super::kill::new_process_marker().unwrap());
        let _owner = super::super::kill::session_processes_scoped(&owner);
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "sleep 30 & exit 0"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        let mut child = super::super::kill::spawn_owned(&mut command).unwrap();
        child.wait().unwrap();
        super::super::kill::forget_child(child.id());
        let files: Vec<_> = std::fs::read_dir(home.join("tool-lifetimes")).unwrap().map(|entry| entry.unwrap().path()).collect();
        assert_eq!(files.len(), 1, "a live descendant lost its recovery record when its root was reaped");
        let record = read_record(&files[0]).unwrap();
        let observed = marker_processes(&std::collections::HashSet::from([record.marker.unwrap()])).unwrap();
        let descendants: Vec<_> = observed.into_values().flatten().collect();
        assert!(!descendants.is_empty(), "the control left no surviving marked descendant");
        for process in &descendants { super::super::kill::stop_observed_for_recovery(process.pid, process.started).unwrap(); }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline && std::fs::read_dir(home.join("tool-lifetimes")).unwrap().next().is_some() {
            retire_finished_processes();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let remaining = std::fs::read_dir(home.join("tool-lifetimes")).unwrap().count();
        std::fs::remove_dir_all(home).unwrap();
        assert_eq!(remaining, 0, "a completed descendant tree retained its recovery record");
    }

    #[test]
    fn an_already_removed_recorded_group_has_nothing_to_warn_about() {
        let home = root("removed-group");
        let path = home.join("finished-group");
        std::fs::create_dir(&path).unwrap();
        let metadata = std::fs::metadata(&path).unwrap();
        let group = Group { path: path.clone(), device: metadata.dev(), inode: metadata.ino() };
        std::fs::remove_dir(path).unwrap();
        let mut notices = Vec::new();
        let done = sweep_group(&group, current_record().unwrap().owner, &mut notices).unwrap();
        std::fs::remove_dir_all(home).unwrap();
        assert!(done && notices.is_empty(), "a removed completed group generated a recovery warning: {notices:?}");
    }

    #[test]
    fn a_reaped_tool_retires_its_process_recovery_record() {
        let home = root("completed-process");
        let layout = crate::storage::Layout::at(&home);
        start(&layout).unwrap();
        let registry = crate::daemon::registry::Registry::new(&home, crate::daemon::perm::Broker::new());
        let _scope = crate::daemon::registry::WorkerRegistry::enter(registry);
        let mut command = std::process::Command::new("sleep");
        command.arg("0.1");
        let mut child = super::super::kill::spawn_owned(&mut command).unwrap();
        assert_eq!(std::fs::read_dir(home.join("tool-lifetimes")).unwrap().count(), 1, "the control recorded no process");
        child.wait().unwrap();
        super::super::kill::forget_child(child.id());
        let retained = std::fs::read_dir(home.join("tool-lifetimes")).unwrap().count();
        std::fs::remove_dir_all(home).unwrap();
        assert_eq!(retained, 0, "a reaped tool left a recovery record for the next restart");
    }

    #[test]
    fn daemon_restarts_and_distinct_homes_keep_their_own_recovery_roots() {
        let first = root("first-home");
        let second = root("second-home");
        let _first = RecoveryRoot(first.clone());
        let _second = RecoveryRoot(second.clone());
        let layouts = [crate::storage::Layout::at(&first), crate::storage::Layout::at(&second)];
        for layout in &layouts { start(layout).unwrap(); }
        start(&layouts[0]).unwrap();
        let mut paths = Vec::new();
        for layout in &layouts {
            let registry = crate::daemon::registry::Registry::new(layout.root(), crate::daemon::perm::Broker::new());
            let _scope = crate::daemon::registry::WorkerRegistry::enter(registry);
            let mut command = std::process::Command::new("true");
            let launch = begin(&mut command).unwrap().unwrap();
            paths.push(launch.path);
        }
        let correctly_filed = paths.iter().zip(layouts.iter()).all(|(path, layout)| path.parent() == Some(layout.root().join("tool-lifetimes").as_path()));
        std::fs::remove_dir_all(first).unwrap();
        std::fs::remove_dir_all(second).unwrap();
        assert!(correctly_filed, "a tool was recorded under another daemon's home");
    }

    #[test]
    fn stale_process_identities_and_other_boots_never_select_a_live_process() {
        for case in 0..4 {
            let root = root("identity-control");
            let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
            let target = identity(child.id()).unwrap().0;
            let mut record = current_record().unwrap();
            record.process = Some(target);
            if case != 2 { record.owner.started = record.owner.started.wrapping_add(1); }
            if case == 0 { record.process.as_mut().unwrap().started = target.started.wrapping_add(1); }
            if case == 1 { record.boot.push_str("-different"); }
            if case == 3 { record.namespace = record.namespace.wrapping_add(1); }
            let path = root.join("record.json");
            persist(&path, &record).unwrap();
            let result = sweep(&root);
            let survived = child.try_wait().unwrap().is_none();
            let live_owner_kept = path.exists();
            let _ = child.kill();
            child.wait().unwrap();
            std::fs::remove_dir_all(root).unwrap();
            result.unwrap();
            assert!(survived, "a stale lifetime selected a live process");
            assert_eq!(live_owner_kept, case >= 2, "a live daemon's recovery record was removed");
        }
    }

    #[test]
    fn a_replaced_cgroup_directory_does_not_keep_the_old_identity() {
        let root = root("directory-identity");
        let path = root.join("group");
        std::fs::create_dir(&path).unwrap();
        let metadata = std::fs::metadata(&path).unwrap();
        let group = Group { path: path.clone(), device: metadata.dev(), inode: metadata.ino() };
        assert!(same_group(&group));
        std::fs::rename(&path, root.join("previous")).unwrap();
        std::fs::create_dir(&path).unwrap();
        let retained_identity = same_group(&group);
        std::fs::remove_dir_all(root).unwrap();
        assert!(!retained_identity, "a replacement directory inherited another group's authority");
    }

    #[test]
    fn cgroup_members_are_read_from_the_held_directory_after_a_replacement() {
        let root = root("held-directory");
        let path = root.join("group");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("cgroup.procs"), "original").unwrap();
        let directory = crate::tools::beneath::directory_beneath(&root, &path).unwrap();
        std::fs::rename(&path, root.join("previous")).unwrap();
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("cgroup.procs"), "replacement").unwrap();
        let members = group_members(&directory);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(members.unwrap(), "original", "recovery followed the replacement rather than its held group");
    }

    #[test]
    fn unavailable_process_handles_stop_the_tool_and_retire_its_record() {
        recovery_with_process_handle_error(libc::ENOSYS, true);
    }

    #[test]
    fn denied_process_handles_report_the_tool_and_keep_its_record() {
        recovery_with_process_handle_error(libc::EPERM, false);
    }

    fn recovery_with_process_handle_error(errno: i32, should_stop: bool) {
        let filter = [
            libc::sock_filter { code: (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16, jt: 0, jf: 0, k: 0 },
            libc::sock_filter { code: (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16, jt: 0, jf: 1, k: libc::SYS_pidfd_open as u32 },
            libc::sock_filter { code: (libc::BPF_RET | libc::BPF_K) as u16, jt: 0, jf: 0, k: libc::SECCOMP_RET_ERRNO | errno as u32 },
            libc::sock_filter { code: (libc::BPF_RET | libc::BPF_K) as u16, jt: 0, jf: 0, k: libc::SECCOMP_RET_ALLOW },
        ];
        let program = libc::sock_fprog { len: filter.len() as u16, filter: filter.as_ptr() as *mut libc::sock_filter };
        // SAFETY: this test thread installs a four-instruction filter held alive throughout these calls.
        unsafe {
            assert_eq!(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0), 0);
            assert_eq!(libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program), 0);
        }
        let root = root("process-handle-refusal");
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let mut record = current_record().unwrap();
        record.owner.started = record.owner.started.wrapping_add(1);
        record.process = Some(identity(child.id()).unwrap().0);
        let path = root.join("record.json");
        persist(&path, &record).unwrap();
        let target = record.process.unwrap();
        let stale = super::super::kill::stop_observed_for_recovery(target.pid, target.started.wrapping_add(1)).unwrap();
        let stale_spared = child.try_wait().unwrap().is_none();
        let notices = sweep(&root).unwrap();
        let survived = child.try_wait().unwrap().is_none();
        let kept = path.exists();
        let _ = child.kill();
        child.wait().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(!stale && stale_spared, "a stale lifetime selected a live process without a process handle");
        assert_eq!(survived, !should_stop, "recovery did not honor the process-handle failure: {notices:?}");
        assert_eq!(kept, !should_stop, "the recovery record did not match the completed work: {notices:?}");
        if should_stop {
            assert!(notices.iter().any(|notice| notice.contains("it was stopped")), "{notices:?}");
            assert!(notices.iter().all(|notice| !notice.contains("could not be stopped")), "{notices:?}");
        } else {
            assert!(notices.iter().any(|notice| notice.contains(&format!("pid {},", child.id())) && notice.contains("could not be stopped") && notice.contains("Keeping it healthy, Tool recovery")), "{notices:?}");
        }
    }

    #[test]
    fn each_malformed_record_shape_is_named_with_its_repair_and_kept() {
        let root = root("malformed-shapes");
        std::fs::create_dir_all(root.join("a-folder.json")).unwrap();
        std::fs::write(root.join("too-large.json"), vec![b' '; 65537]).unwrap();
        std::fs::write(root.join("fields.json"), "{\"boot\": \"one\"}").unwrap();
        let notices = sweep(&root).unwrap();
        let kept = ["a-folder.json", "too-large.json", "fields.json"].iter().all(|name| root.join(name).exists());
        std::fs::remove_dir_all(root).unwrap();
        for (record, words) in [("a-folder.json", "the recovery record is not a regular file"), ("too-large.json", "the recovery record is too large"), ("fields.json", "the recovery record has invalid lifetime fields")] {
            assert!(notices.iter().any(|notice| notice.contains(record) && notice.contains(words) && notice.contains("inspect the recorded tools and move the invalid recovery record aside after stopping them") && notice.contains("not signaled")), "{record}: {notices:?}");
        }
        assert!(kept, "a malformed record was acted on instead of being reported");
    }

    #[test]
    fn a_tool_lifetimes_path_that_is_not_a_directory_here_refuses_recovery() {
        let home = root("lifetimes-link");
        let at = home.join("tool-lifetimes");
        std::fs::create_dir_all(home.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(home.join("elsewhere"), &at).unwrap();
        let refused = start(&crate::storage::Layout::at(&home));
        std::fs::remove_dir_all(&home).unwrap();
        let said = refused.expect_err("a linked tool-lifetimes directory was used").to_string();
        assert!(said.contains("Tool recovery refused: tool-lifetimes is not a directory owned here") && said.contains("restore the tool-lifetimes directory under the configured data home"), "{said}");
    }

    #[test]
    fn an_unreadable_or_invalid_record_is_reported_and_retained() {
        let root = root("invalid-record");
        let path = root.join("invalid.json");
        std::fs::write(&path, "{").unwrap();
        let notices = sweep(&root).unwrap();
        let retained = path.exists();
        std::fs::remove_dir_all(root).unwrap();
        assert!(retained);
        assert!(notices.iter().any(|notice| notice.contains("could not be read") && notice.contains("not signaled")), "{notices:?}");
    }

    #[test]
    fn an_unreadable_record_names_the_step_that_stops_it_being_named_again() {
        let root = root("unreadable-step");
        let path = root.join("cut-short.json");
        std::fs::write(&path, "{").unwrap();
        let first = sweep(&root).unwrap();
        let step = crate::storage::set_aside_step(&path);
        let named = first.iter().any(|notice| notice.contains(&path.display().to_string()) && notice.contains(&step));
        let mut aside = path.as_os_str().to_owned();
        aside.push(".damaged");
        std::fs::rename(&path, &aside).unwrap();
        let after = sweep(&root).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(named, "the record is named at every start with no step that clears it: {first:?}");
        assert!(after.is_empty(), "the step the notice named did not stop the notice: {after:?}");
    }
}

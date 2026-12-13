#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus};
use std::time::{Duration, Instant};

#[path = "reads.rs"]
mod reads;

const GRACE: Duration = Duration::from_secs(45);

pub struct Owned {
    child: Option<Child>,
}

impl Owned {
    pub fn adopt(child: Child) -> Owned {
        Owned { child: Some(child) }
    }

    fn held(&mut self) -> &mut Child {
        self.child
            .as_mut()
            .expect("the process was handed over and this guard no longer holds it")
    }

    pub fn pid(&self) -> u32 {
        self.child
            .as_ref()
            .expect("the process was handed over and this guard no longer holds it")
            .id()
    }

    pub fn wait(&mut self) -> std::io::Result<ExitStatus> {
        self.held().wait()
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        self.held().try_wait()
    }

    pub fn take_stdin(&mut self) -> Option<std::process::ChildStdin> {
        self.held().stdin.take()
    }

    pub fn take_stdout(&mut self) -> Option<std::process::ChildStdout> {
        self.held().stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<std::process::ChildStderr> {
        self.held().stderr.take()
    }

    pub fn typed_output(mut self, input: &str) -> std::io::Result<std::process::Output> {
        use std::io::Write as _;
        if let Some(stdin) = self.held().stdin.as_mut() {
            match stdin
                .write_all(input.as_bytes())
                .and_then(|()| stdin.flush())
            {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => {}
                Err(err) => return Err(err),
            }
        }
        let child = self.child.take().expect("the guard holds the process here");
        child.wait_with_output()
    }

    pub fn output(self) -> std::io::Result<std::process::Output> {
        self.typed_output("")
    }

    pub fn kill(&mut self) -> std::io::Result<()> {
        self.held().kill()
    }

    pub fn stop(self) {}

    pub fn kill_hard(mut self) {
        let child = self.held();
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        let Some(child) = self.child.as_mut() else {
            return;
        };
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        let started = descendants_of(child.id() as i32, Path::new(PROC));
        // SAFETY: our own child, and it has not been reaped — checked above —
        // so the id cannot have been recycled onto an unrelated process.
        unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
        let deadline = Instant::now() + GRACE;
        while Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                Err(_) => break,
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        for (pid, start) in started {
            if start_time(pid, Path::new(PROC)) == Some(start) {
                // SAFETY: the pid still names the process this guard's child started,
                // because its start time is the one read while the child held it.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}

fn stat_fields(pid: i32, proc_root: &Path) -> Option<Vec<String>> {
    let path = proc_root.join(pid.to_string()).join("stat");
    let stat = match std::fs::read_to_string(&path) {
        Ok(stat) => stat,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            eprintln!("{} cannot be read ({err}), so this process is not stopped by the guard", path.display());
            return None;
        }
    };
    let (_, rest) = stat.rsplit_once(") ")?;
    Some(rest.split_whitespace().map(str::to_string).collect())
}

pub(super) fn start_time(pid: i32, proc_root: &Path) -> Option<u64> {
    stat_fields(pid, proc_root)?.get(19)?.parse().ok()
}

pub fn descendants_of(root: i32, proc_root: &Path) -> Vec<(i32, u64)> {
    let mut parents: Vec<(i32, i32, u64)> = Vec::new();
    let entries = match std::fs::read_dir(proc_root) {
        Ok(entries) => entries,
        Err(err) => {
            eprintln!(
                "{} cannot be listed ({err}), so what the guarded child started is not stopped",
                proc_root.display()
            );
            return Vec::new();
        }
    };
    {
        for entry in entries.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<i32>().ok()) else {
                continue;
            };
            let Some(fields) = stat_fields(pid, proc_root) else {
                continue;
            };
            let (Some(ppid), Some(start)) = (
                fields.get(1).and_then(|f| f.parse::<i32>().ok()),
                fields.get(19).and_then(|f| f.parse::<u64>().ok()),
            ) else {
                continue;
            };
            parents.push((pid, ppid, start));
        }
    }
    let mut found: Vec<(i32, u64)> = Vec::new();
    let mut frontier = vec![root];
    while let Some(parent) = frontier.pop() {
        for (pid, _, start) in parents.iter().filter(|(_, ppid, _)| *ppid == parent) {
            if !found.iter().any(|(seen, _)| seen == pid) {
                found.push((*pid, *start));
                frontier.push(*pid);
            }
        }
    }
    found
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stray {
    pub pid: i32,
    pub cwd: String,
    pub command: String,
}

impl Stray {
    fn orphaned(&self) -> bool {
        self.cwd.ends_with(" (deleted)")
    }
}

pub const PROC: &str = "/proc";

pub fn suite_processes(bin: &str, scratch_root: &Path) -> Vec<Stray> {
    suite_processes_under(Path::new(PROC), bin, scratch_root)
}

pub fn suite_processes_under(proc_root: &Path, bin: &str, scratch_root: &Path) -> Vec<Stray> {
    let mut found = Vec::new();
    let entries = std::fs::read_dir(proc_root).unwrap_or_else(|err| {
        panic!(
            "the process table at {} cannot be listed, so nothing here says \
             whether a process was leaked: {err}",
            proc_root.display()
        )
    });
    for entry in entries {
        let entry = entry.unwrap_or_else(|err| {
            panic!(
                "an entry of the process table at {} cannot be read, so nothing here \
                 says whether a process was leaked: {err}",
                proc_root.display()
            )
        });
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<i32>().ok())
        else {
            continue;
        };
        let raw = match std::fs::read(proc_root.join(pid.to_string()).join("cmdline")) {
            Ok(raw) => raw,
            Err(err) if reads::unreadable_process(&err) => continue,
            Err(err) => panic!("what process {pid} is running cannot be read: {err}"),
        };
        let argv: Vec<&[u8]> = raw
            .split(|byte| *byte == 0)
            .filter(|part| !part.is_empty())
            .collect();
        if argv.first().copied() != Some(bin.as_bytes()) {
            continue;
        }
        let command = argv
            .iter()
            .map(|part| String::from_utf8_lossy(part).into_owned())
            .collect::<Vec<String>>()
            .join(" ");
        let cwd = match std::fs::read_link(proc_root.join(pid.to_string()).join("cwd")) {
            Ok(cwd) => cwd,
            Err(err) if reads::unreadable_process(&err) => continue,
            Err(err) => panic!("where process {pid} is running cannot be read: {err}"),
        };
        let cwd = cwd.to_string_lossy().into_owned();
        if !PathBuf::from(cwd.trim_end_matches(" (deleted)")).starts_with(scratch_root) {
            continue;
        }
        found.push(Stray { pid, cwd, command });
    }
    found
}

pub fn strays(bin: &str, scratch_root: &Path) -> Vec<Stray> {
    suite_processes(bin, scratch_root)
        .into_iter()
        .filter(Stray::orphaned)
        .collect()
}

pub fn settled_strays(bin: &str, scratch_root: &Path) -> Vec<Stray> {
    let first = strays(bin, scratch_root);
    if first.is_empty() {
        return first;
    }
    std::thread::sleep(Duration::from_secs(3));
    let second = strays(bin, scratch_root);
    first
        .into_iter()
        .filter(|one| second.iter().any(|other| other.pid == one.pid))
        .collect()
}

pub fn alive(pid: i32) -> bool {
    alive_under(Path::new(PROC), pid)
}

pub fn alive_under(proc_root: &Path, pid: i32) -> bool {
    let stat = match std::fs::read_to_string(proc_root.join(pid.to_string()).join("stat")) {
        Ok(stat) => stat,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound || err.raw_os_error() == Some(libc::ESRCH) => {
            return false;
        }
        Err(err) => panic!("whether process {pid} is still running cannot be read: {err}"),
    };
    let Some(after_name) = stat.rsplit_once(") ") else {
        panic!("the process entry for {pid} does not carry a state: {stat:?}")
    };
    !after_name.1.starts_with('Z')
}

pub fn wait_for_exit(pid: i32, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if !alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    !alive(pid)
}


pub fn stop_daemon(home: &Path) {
    let expected = format!("RESOLUTE_HOME={}", home.display());
    let mut pids = Vec::new();
    let layout = resolute::storage::Layout::at(home.to_path_buf());
    match reads::absent_or_try_read(&layout.pid()) {
        Ok(raw) => { if let Ok(pid) = raw.trim().parse::<i32>() { pids.push(pid); } }
        Err(err) => eprintln!("fixture daemon PID cannot be read: {err}"),
    }
    {
        for entry in reads::absent_or_list(Path::new(PROC)) {
            let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<i32>().ok()) else { continue; };
            let Some(env) = reads::a_process_file(&entry.path().join("environ")) else { continue; };
            let Some(command) = reads::a_process_file(&entry.path().join("cmdline")) else { continue; };
            let argv: Vec<_> = command.split(|b| *b == 0).collect();
            if argv.get(1) == Some(&b"daemon".as_slice()) && argv.get(2) == Some(&b"start".as_slice())
                && env.split(|b| *b == 0).any(|item| item == expected.as_bytes()) && !pids.contains(&pid) {
                pids.push(pid);
            }
        }
    }
    for pid in pids.into_iter().filter(|pid| *pid > 1) { stop_daemon_pid(home, pid); }
}

fn stop_daemon_pid(home: &Path, pid: i32) {
    let expected = format!("RESOLUTE_HOME={}", home.display());
    let owns = || reads::a_process_file(Path::new(&format!("/proc/{pid}/environ"))).is_some_and(|env| env.split(|b| *b == 0).any(|item| item == expected.as_bytes()));
    let started = start_time(pid, Path::new(PROC));
    if !owns() || started.is_none() { return; }
    let descendants = descendants_of(pid, Path::new(PROC));
    // SAFETY: the process carries this fixture's unique home and its start time was captured.
    unsafe { libc::kill(pid, libc::SIGTERM); }
    let _ = wait_for_exit(pid, Duration::from_secs(1));
    for (child, began) in descendants {
        if start_time(child, Path::new(PROC)) == Some(began) {
            // SAFETY: the start time still identifies this fixture daemon's descendant.
            unsafe { libc::kill(child, libc::SIGKILL); }
        }
    }
    if owns() && start_time(pid, Path::new(PROC)) == started {
        // SAFETY: both the fixture home and process start time still match.
        unsafe { libc::kill(pid, libc::SIGKILL); }
        let _ = wait_for_exit(pid, Duration::from_secs(1));
    }
}

pub struct FixtureRoot(pub PathBuf);
impl Drop for FixtureRoot {
    fn drop(&mut self) {
        stop_daemon(&self.0.join("home"));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

thread_local! {
    static FIXTURE_ROOTS: std::cell::RefCell<Vec<FixtureRoot>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn scratch_until_thread_exit(root: PathBuf) -> PathBuf {
    FIXTURE_ROOTS.with(|held| held.borrow_mut().push(FixtureRoot(root.clone())));
    root
}

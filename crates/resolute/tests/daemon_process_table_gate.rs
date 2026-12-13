use std::path::PathBuf;

#[path = "common/processes.rs"]
mod process_guard;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

fn scratch() -> PathBuf {
    resolute::storage::scratch::root()
}

struct Table {
    root: PathBuf,
}

impl Table {
    fn new(tag: &str) -> Table {
        let root = scratch().join(format!("table-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Table { root }
    }

    fn process(&self, pid: i32) -> PathBuf {
        let dir = self.root.join(pid.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn daemon(&self, pid: i32) -> PathBuf {
        let dir = self.process(pid);
        let mut argv = Vec::new();
        for part in [BIN, "daemon", "start"] {
            argv.extend_from_slice(part.as_bytes());
            argv.push(0);
        }
        std::fs::write(dir.join("cmdline"), argv).unwrap();
        dir
    }
}

impl Drop for Table {
    fn drop(&mut self) {
        for entry in std::fs::read_dir(&self.root).into_iter().flatten().flatten() {
            let _ = std::fs::set_permissions(
                entry.path(),
                std::os::unix::fs::PermissionsExt::from_mode(0o755),
            );
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn refusal(body: impl FnOnce()) -> String {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body));
    let panic = outcome.expect_err(
        "the scan answered a question it could not read rather than refusing, so \
         a clean report from it says nothing",
    );
    match panic.downcast_ref::<String>() {
        Some(said) => said.clone(),
        None => match panic.downcast_ref::<&str>() {
            Some(said) => said.to_string(),
            None => panic!("the refusal carries no message this test can read"),
        },
    }
}

#[test]
fn a_process_table_that_cannot_be_listed_is_refused_rather_than_reported_empty() {
    let table = Table::new("unlistable");
    let not_a_directory = table.root.join("file");
    std::fs::write(&not_a_directory, "").unwrap();

    let said = refusal(|| {
        process_guard::suite_processes_under(&not_a_directory, BIN, &table.root);
    });
    assert!(
        said.contains("cannot be listed"),
        "the refusal does not say the process table could not be listed: {said}"
    );
}

#[test]
fn a_command_line_that_cannot_be_read_is_refused_rather_than_skipped() {
    let table = Table::new("unreadable-cmdline");
    let dir = table.process(101);
    std::fs::create_dir_all(dir.join("cmdline")).unwrap();

    let said = refusal(|| {
        process_guard::suite_processes_under(&table.root, BIN, &table.root);
    });
    assert!(
        said.contains("101"),
        "the refusal does not name the process it could not read: {said}"
    );
}

#[test]
fn a_process_that_is_gone_or_belongs_to_another_user_is_skipped_and_the_scan_goes_on() {
    let table = Table::new("gone-between");
    table.process(102);
    let forbidden = table.daemon(103);
    std::os::unix::fs::symlink(table.root.join("live (deleted)"), forbidden.join("cwd")).unwrap();
    std::fs::set_permissions(
        &forbidden,
        std::os::unix::fs::PermissionsExt::from_mode(0o000),
    )
    .unwrap();
    let seen = table.daemon(104);
    std::os::unix::fs::symlink(table.root.join("live (deleted)"), seen.join("cwd")).unwrap();

    let found = process_guard::suite_processes_under(&table.root, BIN, &table.root);
    assert!(
        found.iter().any(|stray| stray.pid == 104),
        "the scan stopped at a process it is right to skip, so the daemon beside \
         it was never reported: {found:?}"
    );
}

#[test]
fn a_working_directory_that_cannot_be_read_is_refused() {
    let table = Table::new("unreadable-cwd");
    let dir = table.daemon(105);
    std::fs::write(dir.join("cwd"), "not a link").unwrap();

    let said = refusal(|| {
        process_guard::suite_processes_under(&table.root, BIN, &table.root);
    });
    assert!(
        said.contains("105"),
        "the refusal does not name the daemon whose directory it could not read, \
         which is the one that would have been dropped from the answer: {said}"
    );
}

#[test]
fn whether_a_process_is_running_is_refused_unless_its_entry_says_so() {
    let table = Table::new("liveness");
    assert!(
        !process_guard::alive_under(&table.root, 106),
        "a process with no entry at all was reported as still running"
    );

    let dir = table.process(107);
    std::fs::create_dir_all(dir.join("stat")).unwrap();
    let unreadable = refusal(|| {
        process_guard::alive_under(&table.root, 107);
    });
    assert!(
        unreadable.contains("107"),
        "the refusal does not name the process whose entry it could not read: \
         {unreadable}"
    );

    let dir = table.process(108);
    std::fs::write(dir.join("stat"), "108 (resolute").unwrap();
    let unparsed = refusal(|| {
        process_guard::alive_under(&table.root, 108);
    });
    assert!(
        unparsed.contains("108"),
        "the refusal does not name the process whose entry carries no state: \
         {unparsed}"
    );

    let dir = table.process(109);
    std::fs::write(dir.join("stat"), "109 (resolute) S 1 109 109 0 -1").unwrap();
    assert!(
        process_guard::alive_under(&table.root, 109),
        "a process whose entry says it is sleeping was reported as gone"
    );
}

#[test]
fn a_guard_that_drops_its_child_takes_what_the_child_started_with_it() {
    let dir = resolute::storage::scratch::root().join(format!(
        "guard-grandchild-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let pid_file = dir.join("grandchild.pid");
    let child = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("sleep 900 & echo $! > '{}'; wait", pid_file.display()))
        .spawn()
        .unwrap();
    let guard = process_guard::Owned::adopt(child);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let grandchild = loop {
        match std::fs::read_to_string(&pid_file) {
            Ok(text) if !text.trim().is_empty() => {
                break text.trim().parse::<i32>().expect("the pid file holds a pid");
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => panic!("{} cannot be read: {err}", pid_file.display()),
        }
        assert!(std::time::Instant::now() < until, "the grandchild never started");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    drop(guard);
    let alive = |pid: i32| match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => !stat.contains(") Z"),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => panic!("/proc/{pid}/stat cannot be read: {err}"),
    };
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while alive(grandchild) && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let survived = alive(grandchild);
    if survived {
        // SAFETY: the pid was read from the grandchild this test started.
        unsafe { libc::kill(grandchild, libc::SIGKILL) };
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!survived, "a process the guarded child started outlived the guard");
}

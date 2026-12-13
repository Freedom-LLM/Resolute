#[path = "common/reads.rs"]
mod reads;

#[path = "common/call_text.rs"]
mod call_text;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn exclusive() -> std::sync::MutexGuard<'static, ()> {
    ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn scratch() -> PathBuf {
    resolute::storage::scratch::root()
}

struct RawRig {
    root: PathBuf,
}

impl RawRig {
    fn new(tag: &str) -> RawRig {
        let root = scratch().join(format!(
            "resolute-leakgate-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::write(
            root.join("home/config.toml"),
            "[daemon]\nshutdown_grace_secs = 1\n",
        )
        .unwrap();
        RawRig { root }
    }

    fn spawn(&self) -> std::process::Child {
        let child = Command::new(BIN)
            .args(["daemon", "start"])
            .current_dir(self.root.join("project"))
            .env("RESOLUTE_HOME", self.root.join("home"))
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the daemon did not start");
        let socket = self.root.join("home/resolute.sock");
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline && !socket.exists() {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(socket.exists(), "the daemon never opened its socket");
        child
    }
}

fn removed_from_under_its_daemon(root: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match std::fs::remove_dir_all(root) {
            Ok(()) => return,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Err(err) => panic!("{} could not be removed from under its daemon: {err}", root.display()),
        }
    }
}

impl Drop for RawRig {
    fn drop(&mut self) {
        process_guard::stop_daemon(&self.root.join("home"));
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_daemon_that_outlives_its_directory_is_found_by_the_scan() {
    let _serialized = exclusive();
    let rig = RawRig::new("control");
    let child = rig.spawn();
    let pid = child.id() as i32;
    drop(child);
    removed_from_under_its_daemon(&rig.root);

    let outcome = std::panic::catch_unwind(|| {
        let found = process_guard::strays(BIN, &scratch());
        assert!(
            found.iter().any(|stray| stray.pid == pid),
            "the scan did not see a daemon that was leaked on purpose, so a \
             clean report from it means nothing. Leaked pid {pid}; the scan \
             saw {found:?}"
        );

        let live = RawRig::new("live");
        let mut running = live.spawn();
        let running_pid = running.id() as i32;
        let seen = process_guard::strays(BIN, &scratch());
        let verdict = seen.iter().any(|stray| stray.pid == running_pid);
        let _ = running.kill();
        let _ = running.wait();
        assert!(
            !verdict,
            "the scan called a daemon a stray while its own fixture directory \
             was still on disk, so every concurrent gate would fail this"
        );
    });

    unsafe { libc::kill(pid, libc::SIGKILL) };
    unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
    assert!(
        process_guard::wait_for_exit(pid, Duration::from_secs(30)),
        "the control could not clean up after itself: {pid} is still running"
    );
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }

    let after = process_guard::strays(BIN, &scratch());
    assert!(
        !after.iter().any(|stray| stray.pid == pid),
        "the scan still reports a daemon that has exited: {after:?}"
    );
}

#[test]
fn a_product_process_that_is_not_the_daemon_is_found_by_the_scan() {
    let _serialized = exclusive();
    let rig = RawRig::new("session");
    let mut child = Command::new(BIN)
        .args(["run", "--no-setup"])
        .current_dir(rig.root.join("project"))
        .env("RESOLUTE_HOME", rig.root.join("home"))
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("`resolute run` did not start");
    let pid = child.id() as i32;
    let _keyboard = child.stdin.take().expect("the session has no stdin pipe");
    drop(child);

    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline && !process_guard::alive(pid) {
        std::thread::sleep(Duration::from_millis(25));
    }
    removed_from_under_its_daemon(&rig.root);

    let outcome = std::panic::catch_unwind(|| {
        let found = process_guard::strays(BIN, &scratch());
        let seen = found.iter().find(|stray| stray.pid == pid);
        assert!(
            seen.is_some(),
            "the scan did not see a leaked session, which is not the daemon and \
             is what a gate actually leaves behind. Leaked pid {pid}; the scan \
             saw {found:?}"
        );
        assert!(
            seen.is_some_and(|stray| stray.command.contains("run")),
            "the scan reports the process without saying what it was running, \
             so a report from it names no gate: {seen:?}"
        );
    });

    unsafe { libc::kill(pid, libc::SIGKILL) };
    unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
    assert!(
        process_guard::wait_for_exit(pid, Duration::from_secs(30)),
        "the control could not clean up after itself: {pid} is still running"
    );
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

#[test]
fn the_guard_stops_the_daemon_when_the_gate_it_serves_panics() {
    let _serialized = exclusive();
    let rig = RawRig::new("panic");
    let pid = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));

    let recorded = pid.clone();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let daemon = Owned::adopt(rig.spawn());
        recorded.store(daemon.pid() as i32, std::sync::atomic::Ordering::SeqCst);
        panic!("what a failed assertion does to the rest of the test body");
    }));
    assert!(
        outcome.is_err(),
        "the gate under test did not actually fail"
    );

    let pid = pid.load(std::sync::atomic::Ordering::SeqCst);
    assert!(pid > 0, "the daemon never started, so nothing was proved");
    assert!(
        process_guard::wait_for_exit(pid, Duration::from_secs(60)),
        "the daemon survived the panic that unwound past every stop the gate \
         could have written: {pid} is still running"
    );
}

#[test]
fn a_fixture_stops_the_daemon_run_started_even_when_its_body_panics() {
    let _serialized = exclusive();
    let rig = RawRig::new("automatic-panic");
    let recorded = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));
    let pid = recorded.clone();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _root = process_guard::FixtureRoot(rig.root.clone());
        let child = Owned::adopt(Command::new(BIN).args(["run", "--no-setup"])
            .current_dir(rig.root.join("project")).env("RESOLUTE_HOME", rig.root.join("home"))
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        let _ = child.output().unwrap();
        let raw = reads::must_read(&rig.root.join("home/resolute.pid"));
        pid.store(raw.trim().parse().unwrap(), std::sync::atomic::Ordering::SeqCst);
        panic!("fixture panic after the CLI child already exited");
    }));
    assert!(outcome.is_err());
    let pid = recorded.load(std::sync::atomic::Ordering::SeqCst);
    assert!(pid > 1, "the CLI never started a daemon");
    assert!(process_guard::wait_for_exit(pid, Duration::from_secs(2)), "the automatically started daemon survived its fixture: {pid}");
}

#[test]
fn a_deleted_fixture_home_still_identifies_its_daemon_for_teardown() {
    let _serialized=exclusive();
    let rig=RawRig::new("deleted-home");
    let mut child=Owned::adopt(rig.spawn());let pid=child.pid() as i32;
    removed_from_under_its_daemon(&rig.root);
    process_guard::stop_daemon(&rig.root.join("home"));
    assert!(process_guard::wait_for_exit(pid,Duration::from_secs(2)),"deleting the PID file defeated fixture teardown: {pid}");
    let _=child.wait();
}

#[test]
fn no_product_process_survived_an_earlier_run() {
    let _serialized = exclusive();
    let strays = process_guard::settled_strays(BIN, &scratch());
    assert!(
        strays.is_empty(),
        "{} product process(es) from an earlier run are still alive, each in a \
         working directory the scratch sweep has already deleted:\n{}\nStop \
         them with `kill <pid>`, then find the gate that started them — the tag \
         in the path is its fixture's.",
        strays.len(),
        strays
            .iter()
            .map(|stray| format!("  {} {} in {}", stray.pid, stray.command, stray.cwd))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

const ALLOWED: &[(&str, &str)] = &[(
    "process_leak_gate.rs",
    "the controls have to produce a real leak, so they spawn one by hand and \
     clean up by pid",
)];

#[test]
fn every_product_process_the_suite_spawns_is_handed_to_the_guard() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut sources = Vec::new();
    collect(&tests, &mut sources);
    assert!(
        sources.len() > 50,
        "the walk found only {} source files under {}, which is not this suite \
         — a check that reads nothing passes for the wrong reason",
        sources.len(),
        tests.display()
    );

    let mut unowned = Vec::new();
    let mut excused = Vec::new();
    let mut owned = 0usize;
    for path in &sources {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let body = std::fs::read_to_string(path).unwrap();
        for (line, function) in product_spawns(&body) {
            if let Some((_, why)) = ALLOWED.iter().find(|(file, _)| *file == name) {
                excused.push((name.clone(), *why));
            } else if adopted_at_birth(&function) {
                owned += 1;
            } else {
                unowned.push(format!("  {name}:{line}"));
            }
        }
    }

    assert!(
        unowned.is_empty(),
        "the product is spawned without being handed straight to the guard:\n{}\n\
         Wrap the spawn in `Owned::adopt(...)` so the guard owns the process \
         from the moment it exists — a panic between spawning and waiting \
         leaves an unowned child running after the test that made it.",
        unowned.join("\n")
    );
    assert!(
        owned > 10,
        "only {owned} guarded spawn(s) were found, so this rule is watching \
         almost nothing — the shape it matches has probably changed"
    );
    for (file, why) in ALLOWED {
        assert!(
            excused.iter().any(|(name, _)| name == file),
            "`{file}` is excused for `{why}`, and it no longer spawns the \
             product at all. Remove the row: an exemption that outlives its \
             reason is a hole nobody is watching."
        );
    }
}

fn product_spawns(source: &str) -> Vec<(usize, String)> {
    let code = call_text::code_mask(source);
    let functions = regex::Regex::new(r"\bfn\s+\w+").unwrap();
    let mut ranges = Vec::new();
    for function in functions.find_iter(&code) {
        let Some(open) = code[function.end()..].find('{').map(|at| function.end() + at) else { continue };
        let mut depth = 0;
        for (at, c) in code[open..].char_indices() {
            if c == '{' { depth += 1; }
            if c == '}' { depth -= 1; }
            if depth == 0 {
                ranges.push((function.start(), open + at + 1));
                break;
            }
        }
    }
    let spawns = regex::Regex::new(r"\.\s*spawn\s*\(\s*\)").unwrap();
    let mut found = Vec::new();
    for spawn in spawns.find_iter(&code) {
        let Some((start, _)) = ranges.iter().rev().find(|(start, end)| *start < spawn.start() && *end >= spawn.end()) else { continue };
        let prefix = call_text::as_live_tokens(&code[*start..spawn.end()]);
        if spawn_names_the_product(&prefix) {
            found.push((code[..spawn.start()].matches('\n').count() + 1, prefix));
        }
    }
    found
}

fn spawn_names_the_product(prefix: &str) -> bool {
    let mut start = 0;
    let mut depth = 0;
    for (at, c) in prefix.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ';' if depth == 0 => start = at + 1,
            _ => {}
        }
    }
    let expression = &prefix[start..];
    if names_the_product(expression) { return true; }
    let bindings = regex::Regex::new(r"\blet\s+(?:mut\s+)?(\w+)(?:\s*:[^=;]+)?=").unwrap();
    let mut products = std::collections::BTreeMap::new();
    for binding in bindings.captures_iter(prefix) {
        let tail = &prefix[binding.get(0).unwrap().end()..];
        let value = tail.split(';').next().unwrap_or(tail);
        products.insert(binding[1].to_string(), names_the_product(value));
    }
    products.into_iter().any(|(name, product)| product && expression.contains(&format!("{name}.")))
}

const PRODUCT_SPAWN: &[&str] = &[
    "Command::new(BIN)",
    "Command::new(common::BIN)",
    "self .command(",
    "self.command(",
];

fn names_the_product(function: &str) -> bool {
    PRODUCT_SPAWN.iter().any(|shape| function.contains(shape))
}

fn adopted_at_birth(prefix: &str) -> bool {
    let Some(spawn) = prefix.rfind(".spawn()") else { return false };
    prefix[..spawn].match_indices("Owned::adopt(").any(|(at, _)| {
        if prefix[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') { return false; }
        let mut depth = 1;
        for c in prefix[at + "Owned::adopt(".len()..spawn].chars() {
            if c == '(' { depth += 1; }
            if c == ')' { depth -= 1; }
            if depth == 0 { return false; }
        }
        depth > 0
    })
}

fn collect(directory: &Path, into: &mut Vec<PathBuf>) {
    for entry in reads::absent_or_list(directory) {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, into);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            into.push(path);
        }
    }
}

#[test]
fn cleanup_ownership_is_checked_at_each_individual_spawn() {
    for (text, expected) in [
        ("fn one() { let child = Owned::adopt(Command::new(BIN).spawn().unwrap()); }", vec![true]),
        ("fn one() { let child = Command::new(BIN).spawn().unwrap(); }", vec![false]),
        ("fn two() { let first = Owned::adopt(Command::new(BIN).spawn().unwrap()); let second = Command::new(BIN).spawn().unwrap(); }", vec![true, false]),
        ("fn two() { let first = Command::new(BIN).spawn().unwrap(); let second = Owned::adopt(Command::new(BIN).spawn().unwrap()); }", vec![false, true]),
        ("fn two() { let mut command = Command::new(BIN); let first = Owned::adopt(command.spawn().unwrap()); let second = command.spawn().unwrap(); }", vec![true, false]),
        ("fn two() { let mut command: Command = Command::new(BIN); let first = Owned::adopt(command.spawn().unwrap()); let second = command.spawn().unwrap(); }", vec![true, false]),
        ("fn two() { let first = Owned::adopt(Command::new(BIN).spawn().unwrap()); let other = Command::new(PYTHON).spawn().unwrap(); }", vec![true]),
    ] {
        let found = product_spawns(text);
        let owned: Vec<bool> = found.iter().map(|(_, prefix)| adopted_at_birth(prefix)).collect();
        assert_eq!(owned, expected, "{text}");
    }
    let inert = r###"fn one() { let sample = r#"" Command::new(BIN).spawn() ""#; }"###;
    assert!(product_spawns(inert).is_empty());
}

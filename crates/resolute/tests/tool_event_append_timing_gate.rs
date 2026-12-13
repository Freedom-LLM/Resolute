#[path = "common/enforcement.rs"]
mod enforcement;

use resolute::events::{Event, chain, log::EventLog};
use resolute::session::live::LiveSession;
use resolute::storage::{Layout, perms::Policy};
use serde_json::json;

#[test]
fn five_thousand_tool_events_use_the_real_chained_append_path() {
    let (base, memory_backed) = a_scratch_to_time_on();
    let held = HeldFolder::made_new_in(&base);
    let root = held.0.clone();
    let layout = Layout::at(&root);
    resolute::storage::tree::ensure(&layout).unwrap();
    let mut session = LiveSession::start(&layout, Policy::default(), 4096, "/timing/project", "unconfigured", Default::default(), None, None, None, None).unwrap();
    session.transition(resolute::session::state::State::Running, resolute::session::state::Reason::OperatorInitiated).unwrap();
    let id = session.id().to_string();
    drop(session);
    let mut log = EventLog::open(&layout, &id, Policy::default(), 4096).unwrap();
    let first_seq = log.next_seq();
    let timestamp = resolute::events::clock::now_iso8601();
    let began = std::time::Instant::now();
    for index in 0..2500 {
        let call = format!("read-{index}");
        log.append(Event::new(0, &timestamp, &id, "tool_call", json!({"tool":"Read", "call_id":call, "args":{"path":"source.rs"}, "budget_remaining":{}}).as_object().unwrap().clone())).unwrap();
        log.append(Event::new(0, &timestamp, &id, "tool_result", json!({"tool":"Read", "call_id":call, "success":true, "result":{"content":"tool timing fixture"}, "duration_ms":1, "storage":"inline"}).as_object().unwrap().clone())).unwrap();
    }
    let elapsed = began.elapsed();
    assert_eq!(log.next_seq() - first_seq, 5000);
    assert!(log.take_write_fault().is_none(), "the measurement must use fully successful writes");
    assert!(chain::verify(&layout.session_events(&id)).holds());
    match std::fs::read(layout.session(&id).join("events.pending")) {
        Ok(raw) => {
        let receipt: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        let latest = resolute::storage::atomic::read_lines(&layout.session_events(&id)).unwrap().lines.pop().unwrap();
        assert_eq!(receipt["seq"].as_u64(), Some(log.next_seq() - 1));
        assert_eq!(receipt["line_hash"].as_str(), Some(resolute::events::log::sha256_hex(latest.as_bytes()).as_str()));
        }
        Err(error) => panic!("the append receipt for the latest event could not be read, so the chained append path that writes it was not measured: {error}"),
    }
    eprintln!("5000 tool events through EventLog::append on {}: {:.6} seconds", base.display(), elapsed.as_secs_f64());
    match memory_backed {
        true => assert!(
            elapsed < std::time::Duration::from_secs(5),
            "5000 tool events took {:.3} seconds through EventLog::append on the memory-backed scratch {}; the ceiling is 5 seconds, about ten times what this path takes on a loaded build host. On memory the synced receipt costs nothing, so this is the path's own work, not the disk's",
            elapsed.as_secs_f64(),
            base.display()
        ),
        false => enforcement::stood_down(
            "the append path's time",
            Some(&format!("{} is not memory-backed, so 5000 synced appends there time the disk rather than the path", base.display())),
            "this gate on a host whose /dev/shm is tmpfs, or with RESOLUTE_APPEND_TIMING_ROOT set to a tmpfs folder",
        ),
    }
    drop(log);
    drop(held);
    assert!(std::fs::symlink_metadata(&root).is_err(), "the control failed: the timing folder {} was not removed", root.display());
}

struct HeldFolder(std::path::PathBuf);

impl HeldFolder {
    fn made_new_in(base: &std::path::Path) -> HeldFolder {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::MetadataExt;
        let template = std::ffi::CString::new(base.join("tool-append-timing-XXXXXX").as_os_str().as_bytes()).unwrap();
        let mut name = template.into_bytes_with_nul();
        // SAFETY: `name` is a writable NUL-terminated template ending in six X characters, which mkdtemp replaces in place.
        let made = unsafe { libc::mkdtemp(name.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "a fresh timing folder could not be made in {}: {}", base.display(), std::io::Error::last_os_error());
        name.pop();
        let path = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(&name));
        let found = std::fs::symlink_metadata(&path).unwrap();
        // SAFETY: getuid has no preconditions and only reads this process's real user id.
        let me = unsafe { libc::getuid() };
        assert!(
            found.is_dir() && !found.file_type().is_symlink() && found.uid() == me && found.mode() & 0o777 == 0o700,
            "the timing folder {} is not a private folder this account made",
            path.display()
        );
        HeldFolder(path)
    }
}

impl Drop for HeldFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn held_in_memory(path: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(named) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false };
    // SAFETY: statfs is plain old data, so an all-zero value is a valid one for the call below to overwrite.
    let mut found: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `named` is a valid NUL-terminated path and `found` is a writable statfs this call fills.
    if unsafe { libc::statfs(named.as_ptr(), &mut found) } != 0 {
        return false;
    }
    matches!(found.f_type as i64, 0x0102_1994 | 0x8584_58f6)
}

fn a_scratch_to_time_on() -> (std::path::PathBuf, bool) {
    if let Some(chosen) = std::env::var_os("RESOLUTE_APPEND_TIMING_ROOT").map(std::path::PathBuf::from) {
        std::fs::create_dir_all(&chosen).unwrap();
        let memory = held_in_memory(&chosen);
        return (chosen, memory);
    }
    let shm = std::path::PathBuf::from("/dev/shm");
    if held_in_memory(&shm) {
        return (shm, true);
    }
    let scratch = resolute::storage::scratch::root();
    std::fs::create_dir_all(&scratch).unwrap();
    let memory = held_in_memory(&scratch);
    (scratch, memory)
}

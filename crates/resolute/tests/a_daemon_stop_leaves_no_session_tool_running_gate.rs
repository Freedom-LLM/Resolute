use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

use common::{FakeProvider, Reply, processes, reads};

const THE_RULE: &str = "nothing a session started outlives `daemon stop`; a tool process, and \
     every descendant of it including a double fork into a new session, is reaped when the \
     daemon is told to stop, because an operator who stops the daemon and finds work still \
     running has been told something false by the word stop";

struct Tree {
    root: PathBuf,
}

impl Tree {
    fn new(tag: &str) -> Tree {
        let base = match std::env::var_os("RESOLUTE_GATE_SCRATCH") {
            Some(chosen) => {
                let root = PathBuf::from(chosen);
                let _ = std::fs::create_dir_all(&root);
                root
            }
            None => resolute::storage::scratch::root(),
        };
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = base.join(format!(
            "stop-gate-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).expect("the home directory");
        std::fs::create_dir_all(root.join("project")).expect("the project directory");
        Tree { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn socket(&self) -> PathBuf {
        self.home().join("resolute.sock")
    }

    fn configure(&self, base_url: &str) {
        std::fs::write(
            self.home().join("config.toml"),
            format!(
                "[daemon]\nshutdown_grace_secs = 0\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\n\
                 base_url = \"{base_url}\"\napi_key = \"tk-gate-stop-0001\"\n"
            ),
        )
        .expect("the config");
    }

    fn daemon_log(&self) -> String {
        reads::absent_or_read(&self.home().join("daemon.log"))
    }
}

struct RunningDaemon {
    held: processes::Owned,
}

impl RunningDaemon {
    fn start(tree: &Tree) -> RunningDaemon {
        let mut held = processes::Owned::adopt(
            std::process::Command::new(common::BIN)
                .args(["daemon", "start"])
                .current_dir(tree.project())
                .env("RESOLUTE_HOME", tree.home())
                .env("NO_COLOR", "1")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::from(std::fs::File::create(tree.home().join("start.stderr")).unwrap()))
                .spawn()
                .expect("the daemon did not start"),
        );
        let deadline = Instant::now() + Duration::from_secs(20);
        while UnixStream::connect(tree.socket()).is_err() {
            assert!(held.try_wait().unwrap().is_none(), "the daemon exited before serving: {} {}", tree.daemon_log(), reads::absent_or_read(&tree.home().join("start.stderr")));
            assert!(
                Instant::now() < deadline,
                "the daemon never opened {}: {} {}",
                tree.socket().display(), tree.daemon_log(), reads::absent_or_read(&tree.home().join("start.stderr"))
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(200));
        RunningDaemon { held }
    }

    fn pid(&self) -> u32 {
        self.held.pid()
    }

    fn stop(&mut self) {
        let _ = std::process::Command::new("kill")
            .args(["-TERM", &self.held.pid().to_string()])
            .status();
        let deadline = Instant::now() + Duration::from_secs(40);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.held.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the daemon did not exit within 40s of SIGTERM, so stop itself hung");
    }
}

struct Wire {
    stream: UnixStream,
    frames: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl Wire {
    fn open(socket: &Path) -> Wire {
        let stream = UnixStream::connect(socket).expect("the socket accepts a connection");
        let frames = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let held = std::sync::Arc::clone(&frames);
        let reading = stream.try_clone().expect("a read half");
        std::thread::spawn(move || {
            for line in BufReader::new(reading).lines() {
                let Ok(line) = line else { break };
                if let Ok(mut frames) = held.lock() {
                    frames.push(line);
                }
            }
        });
        Wire { stream, frames }
    }

    fn send(&mut self, line: &str) {
        self.stream
            .write_all(format!("{line}\n").as_bytes())
            .expect("the line was sent");
    }

    fn wait_for(
        &self,
        wanted: impl Fn(&serde_json::Value) -> bool,
        within: Duration,
    ) -> Option<serde_json::Value> {
        let deadline = Instant::now() + within;
        let mut seen = 0;
        while Instant::now() < deadline {
            let frames = self.frames.lock().expect("the frames").clone();
            for line in &frames[seen..] {
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(line)
                    && wanted(&value)
                {
                    return Some(value);
                }
            }
            seen = frames.len();
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }
}

fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

fn ppid_of(pid: u32) -> Option<u32> {
    let text = reads::read_for_a_message(&PathBuf::from(format!("/proc/{pid}/stat")));
    let after = text.rsplit(')').next()?;
    after.split_whitespace().nth(1)?.parse().ok()
}

fn pgid_of(pid: u32) -> Option<u32> {
    let text = reads::read_for_a_message(&PathBuf::from(format!("/proc/{pid}/stat")));
    let after = text.rsplit(')').next()?;
    after.split_whitespace().nth(2)?.parse().ok()
}

fn comm_of(pid: u32) -> String {
    reads::read_for_a_message(&PathBuf::from(format!("/proc/{pid}/comm")))
        .trim()
        .to_string()
}

fn descends_from(pid: u32, ancestor: u32) -> bool {
    let mut at = pid;
    for _ in 0..32 {
        match ppid_of(at) {
            Some(parent) if parent == ancestor => return true,
            Some(parent) if parent > 1 => at = parent,
            _ => return false,
        }
    }
    false
}

fn tool_child_of(daemon: u32, comm: &str, within: Duration) -> Option<u32> {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        for entry in reads::absent_or_list(Path::new("/proc")) {
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            if descends_from(pid, daemon) && comm_of(pid) == comm {
                return Some(pid);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

fn process_table(pids: &[u32]) -> String {
    let mut out = String::new();
    for pid in pids {
        let cmd = reads::read_for_a_message(&PathBuf::from(format!("/proc/{pid}/cmdline")))
            .replace('\0', " ");
        out.push_str(&format!(
            "  pid {pid} alive={} cmd={}\n",
            alive(*pid),
            cmd.trim()
        ));
    }
    out
}

struct Outcome {
    _tool: u32,
    escapee: u32,
    tool_alive_before: bool,
    escapee_alive_before: bool,
    escapee_alive_after: bool,
    daemon_log: String,
}

fn drive(tag: &str) -> Outcome {
    let tree = Tree::new(tag);
    let orphan_file = tree.project().join("orphan.pid");
    let command = format!(
        "setsid sh -c 'echo $$ > {0}; exec sleep 300' & echo up; exec tail -f /dev/null",
        orphan_file.display()
    );
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &format!(
                "{{\"command\":{}}}",
                serde_json::to_string(&command).expect("json")
            ),
        ),
        Reply::text("Finished."),
    ]);
    tree.configure(&provider.base_url());
    let mut daemon = RunningDaemon::start(&tree);
    let daemon_pid = daemon.pid();
    let mut wire = Wire::open(&tree.socket());
    wire.send(&format!(
        "{{\"type\":\"session.start\",\"project_path\":{},\"model\":\"test/model\",\"detach\":false}}",
        serde_json::to_string(&tree.project().display().to_string()).expect("json")
    ));
    let started = wire
        .wait_for(
            |frame| {
                matches!(
                    frame.get("type").and_then(|t| t.as_str()),
                    Some("reply") | Some("attached")
                )
            },
            Duration::from_secs(20),
        )
        .expect("the daemon answered the session.start");
    let session_id = started
        .get("session_id")
        .or_else(|| started.get("data").and_then(|d| d.get("session_id")))
        .and_then(|id| id.as_str())
        .unwrap_or_else(|| panic!("the daemon did not start a session: {started}"))
        .to_string();
    wire.send(&format!(
        "{{\"type\":\"input\",\"session_id\":{},\"text\":\"go\"}}",
        serde_json::to_string(&session_id).expect("json")
    ));

    let request = wire
        .wait_for(
            |frame| frame.get("type").and_then(|t| t.as_str()) == Some("perm.request"),
            Duration::from_secs(20),
        )
        .expect("the daemon put the write-class tool call to the operator for permission");
    let call_id = request
        .get("call_id")
        .and_then(|c| c.as_str())
        .expect("the permission request carries the call id")
        .to_string();
    wire.send(&format!(
        "{{\"type\":\"perm.decide\",\"session_id\":{},\"call_id\":{},\"answer\":\"y\"}}",
        serde_json::to_string(&session_id).expect("json"),
        serde_json::to_string(&call_id).expect("json")
    ));

    let tool = tool_child_of(daemon_pid, "tail", Duration::from_secs(20)).unwrap_or_else(|| {
        panic!(
            "the session never ran a tool the daemon parents, so nothing was measured:\n{}\n{}\n{:?}",
            tree.daemon_log(),
            reads::absent_or_list(&tree.home().join("sessions"))
                .into_iter()
                .map(|entry| reads::absent_or_read(&entry.path().join("events.jsonl")))
                .collect::<String>(),
            wire.frames.lock().map(|frames| frames.clone()).unwrap_or_default()
        )
    });

    let deadline = Instant::now() + Duration::from_secs(20);
    let escapee = loop {
        let text = reads::absent_or_read(&orphan_file);
        if let Ok(pid) = text.trim().parse::<u32>() {
            break pid;
        }
        assert!(
            Instant::now() < deadline,
            "the tool never spawned the double-forked setsid escapee, so nothing was measured"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let tool_group = pgid_of(tool);
    assert!(
        pgid_of(escapee) != tool_group && pgid_of(escapee) == Some(escapee),
        "the escapee did not leave the tool's process group with setsid, so a group signal would \
         reach it and this would not test the cgroup sweep: escapee pgid {:?}, tool pgid {:?}",
        pgid_of(escapee),
        tool_group
    );
    let tool_alive_before = alive(tool);
    let escapee_alive_before = alive(escapee);
    let pids = [tool, escapee];
    eprintln!("[{tag}] before stop:\n{}", process_table(&pids));

    daemon.stop();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && alive(escapee) {
        std::thread::sleep(Duration::from_millis(100));
    }
    eprintln!("[{tag}] after stop:\n{}", process_table(&pids));

    let outcome = Outcome {
        _tool: tool,
        escapee,
        tool_alive_before,
        escapee_alive_before,
        escapee_alive_after: alive(escapee),
        daemon_log: tree.daemon_log(),
    };
    for pid in [tool, escapee] {
        let _ = std::process::Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status();
    }
    let _ = std::fs::remove_dir_all(&tree.root);
    outcome
}

#[test]
fn a_long_lived_tool_does_not_survive_a_daemon_stop() {
    let outcome = drive("plain");
    assert!(
        outcome.tool_alive_before,
        "the tool process was not running before the stop, so the stop was not measured"
    );
    assert!(
        outcome.escapee_alive_before,
        "the double-forked setsid escapee was not running before the stop, so the stop was not measured against the case only the cgroup sweep catches"
    );
    assert!(
        outcome
            .daemon_log
            .lines()
            .any(|line| {
                line.starts_with("[")
                    && line.contains("stop: ")
                    && line
                        .split_once("session tool tree")
                        .and_then(|(before, _)| {
                            before
                                .split_whitespace()
                                .filter_map(|word| word.parse::<u32>().ok())
                                .next_back()
                        })
                        .is_some()
            }),
        "{THE_RULE}; the daemon stopped without sweeping for session tool trees, so a double fork that left its process group and was not reaped when its session was detached would outlive the stop. The log names no stop sweep:\n{}",
        outcome.daemon_log
    );
    assert!(
        !outcome.escapee_alive_after,
        "{THE_RULE}; the double-forked setsid escapee {} outlived the daemon stop. It left its process group, so only killing the tool's cgroup reaches it; a stop that does not sweep the cgroup leaves it running",
        outcome.escapee
    );
}


fn exited_tool_children(project: &Path) -> Vec<u32> {
    use std::os::unix::fs::MetadataExt;
    let selected = std::fs::metadata(project).unwrap();
    reads::absent_or_list(Path::new("/proc")).into_iter().filter_map(|entry| {
        let pid = entry.file_name().to_string_lossy().parse::<u32>().ok()?;
        let cwd = std::fs::metadata(entry.path().join("cwd")).ok()?;
        if (cwd.dev(), cwd.ino()) != (selected.dev(), selected.ino()) { return None; }
        let raw = reads::a_process_file(&entry.path().join("cmdline"))?;
        let args: Vec<_> = raw.split(|byte| *byte == 0).filter(|arg| !arg.is_empty()).collect();
        (args.len() == 2 && args[0].ends_with(b"sleep") && [b"4242".as_slice(), b"4243".as_slice()].contains(&args[1])).then_some(pid)
    }).collect()
}

fn stop_after_the_tool_exits(stop_session: bool) -> bool {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|err| err.into_inner());
    let tree = Tree::new(if stop_session { "finished-tool-session" } else { "finished-tool-daemon" });
    let namespaces = resolute::sandbox::spawn::Sandbox::available();
    let release = tree.project().join("release");
    let exact = "setsid sh -c 'sleep 4242 & sleep 4243' > /dev/null 2>&1 & echo started";
    let command = if namespaces { format!("{exact}; while [ ! -f '{}' ]; do sleep 0.02; done", release.display()) } else { exact.to_string() };
    let provider = FakeProvider::start(vec![Reply::tool("Bash", &serde_json::json!({"command": command}).to_string()), Reply::text("Finished.")]);
    tree.configure(&provider.base_url());
    let mut daemon = RunningDaemon::start(&tree);
    let mut wire = Wire::open(&tree.socket());
    wire.send(&serde_json::json!({"type":"session.start", "project_path":tree.project(),"model":"test/model","detach":false}).to_string());
    let started = wire.wait_for(|frame| frame["type"] == "attached" || frame["data"]["session_id"].is_string(), Duration::from_secs(20)).unwrap();
    let session = started.get("session_id").or_else(|| started.get("data").and_then(|data| data.get("session_id"))).and_then(|id| id.as_str()).unwrap().to_string();
    wire.send(&serde_json::json!({"type":"input","session_id":session,"text":"go"}).to_string());
    let request = wire.wait_for(|frame| frame["type"] == "perm.request", Duration::from_secs(20)).unwrap();
    wire.send(&serde_json::json!({"type":"perm.decide","session_id":session,"call_id":request["call_id"],"answer":"y"}).to_string());
    let deadline = Instant::now()+Duration::from_secs(20);
    let children = loop {
        let found = exited_tool_children(&tree.project());
        if found.len() == 2 { break found; }
        if Instant::now() >= deadline {
            for pid in found { let _ = std::process::Command::new("kill").args(["-KILL", &pid.to_string()]).status(); }
            daemon.stop();
            let _ = std::fs::remove_dir_all(&tree.root);
            eprintln!("finished_tool: control did not detach its two children; bounded retry required");
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if namespaces { std::fs::write(&release, "finish").unwrap(); }
    let deadline = Instant::now()+Duration::from_secs(20);
    let completed = loop {
        let events = reads::absent_or_read(&tree.home().join("sessions").join(&session).join("events.jsonl"));
        if events.lines().filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok()).any(|event| event["type"] == "tool_result" && event["payload"]["result"]["stdout"] == "started\n") { break true; }
        if Instant::now() >= deadline { break false; }
        std::thread::sleep(Duration::from_millis(10));
    };
    let running_after_completion = children.iter().filter(|pid| processes::alive(**pid as i32)).copied().collect::<Vec<_>>();
    let namespace_deadline = Instant::now()+Duration::from_secs(2);
    while namespaces && children.iter().any(|pid| alive(*pid)) && Instant::now()<namespace_deadline { std::thread::sleep(Duration::from_millis(10)); }
    let namespace_finished_cleanly = !namespaces || children.iter().all(|pid| !alive(*pid));
    let parented = children.iter().map(|pid| ppid_of(*pid)).collect::<Vec<_>>();
    if stop_session {
        wire.send(&serde_json::json!({"type":"kill","session_id":session,"force":true}).to_string());
    } else { daemon.stop(); }
    let deadline=Instant::now()+Duration::from_secs(8);
    while children.iter().any(|pid| alive(*pid)) && Instant::now()<deadline { std::thread::sleep(Duration::from_millis(20)); }
    let retained = children.iter().filter(|pid| alive(**pid)).copied().collect::<Vec<_>>();
    for pid in exited_tool_children(&tree.project()) { let _=std::process::Command::new("kill").args(["-KILL",&pid.to_string()]).status(); }
    if stop_session { daemon.stop(); }
    let _=std::fs::remove_dir_all(&tree.root);
    eprintln!("finished_tool: namespaces={namespaces} session_stop={stop_session} tool_result_completed={completed} before_parents={parented:?} remaining_process_entries={retained:?}");
    assert!(completed,"the tool did not finish before the stop, so the completed-root case was not measured");
    if namespaces { assert!(namespace_finished_cleanly, "the PID namespace kept a child after its tool finished"); }
    else { assert!(running_after_completion.is_empty(), "what the finished foreground tool left running was still running after it answered: {running_after_completion:?}"); }
    assert!(retained.is_empty(),"a child of an already-finished tool remained after stop, including an unreaped zombie");
    true
}

fn finished_tool_case(stop_session: bool) {
    if !resolute::sandbox::spawn::Sandbox::available() {
        enforcement::stood_down("namespace half of completed-root containment", resolute::sandbox::spawn::unavailable_reason(), "crates/resolute/ops/verify-orphan-reap-in-container.sh");
    }
    if resolute::sandbox::cgroup::delegation().is_some() {
        enforcement::stood_down("completed-root descendants without a delegated cgroup", Some("a private cgroup can end the descendants before this fallback stop case is measured"), "crates/resolute/ops/verify-orphan-reap-in-container.sh");
        return;
    }
    for _ in 0..4 { if stop_after_the_tool_exits(stop_session) { return; } }
    panic!("no completed-tool control detached within four bounded fixture runs");
}

#[test]
fn a_session_stop_reaps_children_after_their_tool_already_exited() { finished_tool_case(true); }

#[test]
fn a_daemon_stop_reaps_children_after_their_tool_already_exited() { finished_tool_case(false); }

fn processes_running(project: &Path, argument: &[u8]) -> Vec<u32> {
    use std::os::unix::fs::MetadataExt;
    let selected = std::fs::metadata(project).unwrap();
    reads::absent_or_list(Path::new("/proc")).into_iter().filter_map(|entry| {
        let pid = entry.file_name().to_string_lossy().parse::<u32>().ok()?;
        let cwd = std::fs::metadata(entry.path().join("cwd")).ok()?;
        if (cwd.dev(), cwd.ino()) != (selected.dev(), selected.ino()) { return None; }
        let raw = reads::a_process_file(&entry.path().join("cmdline"))?;
        let args: Vec<_> = raw.split(|byte| *byte == 0).filter(|arg| !arg.is_empty()).collect();
        (args.len() == 2 && args[0].ends_with(b"sleep") && args[1] == argument && alive(pid)).then_some(pid)
    }).collect()
}

#[test]
fn what_a_background_job_left_running_outlives_a_normal_end_and_not_a_daemon_stop() {
    let tree = Tree::new("background-job-end");
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({"command": "sleep 4244 & echo ready", "background": true, "canary": {"expected_sec": 60}}).to_string()),
        Reply::text("It is running."),
    ]);
    tree.configure(&provider.base_url());
    let mut daemon = RunningDaemon::start(&tree);
    let mut wire = Wire::open(&tree.socket());
    wire.send(&serde_json::json!({"type":"session.start", "project_path":tree.project(),"model":"test/model","detach":false}).to_string());
    let started = wire.wait_for(|frame| frame["type"] == "attached" || frame["data"]["session_id"].is_string(), Duration::from_secs(20)).unwrap();
    let session = started.get("session_id").or_else(|| started.get("data").and_then(|data| data.get("session_id"))).and_then(|id| id.as_str()).unwrap().to_string();
    wire.send(&serde_json::json!({"type":"input","session_id":session,"text":"start it"}).to_string());
    let request = wire.wait_for(|frame| frame["type"] == "perm.request", Duration::from_secs(20)).unwrap();
    wire.send(&serde_json::json!({"type":"perm.decide","session_id":session,"call_id":request["call_id"],"answer":"y"}).to_string());
    let deadline = Instant::now() + Duration::from_secs(20);
    let left = loop {
        let found = processes_running(&tree.project(), b"4244");
        if !found.is_empty() || Instant::now() >= deadline { break found; }
        std::thread::sleep(Duration::from_millis(20));
    };
    let events = tree.home().join("sessions").join(&session).join("events.jsonl");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !reads::absent_or_read(&events).contains("It is running.") && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    wire.send(&serde_json::json!({"type":"end","session_id":session}).to_string());
    let deadline = Instant::now() + Duration::from_secs(20);
    while !reads::absent_or_read(&events).contains("session_end") && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    std::thread::sleep(Duration::from_secs(1));
    let ended = reads::absent_or_read(&events).contains("session_end");
    let after_the_end = left.iter().filter(|pid| alive(**pid)).count();
    daemon.stop();
    let deadline = Instant::now() + Duration::from_secs(8);
    while left.iter().any(|pid| alive(*pid)) && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    let after_the_stop = left.iter().filter(|pid| alive(**pid)).copied().collect::<Vec<_>>();
    for pid in processes_running(&tree.project(), b"4244") { let _ = std::process::Command::new("kill").args(["-KILL", &pid.to_string()]).status(); }
    let _ = std::fs::remove_dir_all(&tree.root);
    eprintln!("background job end: left={left:?} ended={ended} alive_after_end={after_the_end} alive_after_stop={after_the_stop:?}");
    assert_eq!(left.len(), 1, "the background job did not leave its `sleep 4244` running, so nothing was measured");
    assert!(ended, "the session did not end normally, so the end was not measured");
    assert_eq!(after_the_end, 1, "what a background job left running was ended with the session that started it, though a job outlives a session that ends normally");
    assert!(after_the_stop.is_empty(), "{THE_RULE}; what a background job left running outlived the daemon stop: {after_the_stop:?}");
}

fn detached_job_case(background: bool, kill_session: bool) {
    let tree = Tree::new(if background { "detached-job" } else { "detached-stray" });
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &{ let mut call = serde_json::json!({"command": "setsid sh -c 'exec sleep 4245' </dev/null >/dev/null 2>&1 & echo ready", "background": background}); if background { call["canary"] = serde_json::json!({"expected_sec": 60}); } call }.to_string()),
        Reply::text("It is running."),
    ]);
    tree.configure(&provider.base_url());
    let mut daemon = RunningDaemon::start(&tree);
    let mut wire = Wire::open(&tree.socket());
    wire.send(&serde_json::json!({"type":"session.start", "project_path":tree.project(),"model":"test/model","detach":false}).to_string());
    let started = wire.wait_for(|frame| frame["type"] == "attached" || frame["data"]["session_id"].is_string(), Duration::from_secs(20)).unwrap();
    let session = started.get("session_id").or_else(|| started.get("data").and_then(|data| data.get("session_id"))).and_then(|id| id.as_str()).unwrap().to_string();
    wire.send(&serde_json::json!({"type":"input","session_id":session,"text":"start it"}).to_string());
    let request = wire.wait_for(|frame| frame["type"] == "perm.request", Duration::from_secs(20)).unwrap();
    wire.send(&serde_json::json!({"type":"perm.decide","session_id":session,"call_id":request["call_id"],"answer":"y"}).to_string());
    let deadline = Instant::now() + Duration::from_secs(20);
    let left = loop {
        let found = processes_running(&tree.project(), b"4245");
        if !found.is_empty() || Instant::now() >= deadline { break found; }
        std::thread::sleep(Duration::from_millis(20));
    };
    if let Some(pid) = left.first() { assert_eq!(pgid_of(*pid), Some(*pid), "the child did not leave its job group"); }
    let events = tree.home().join("sessions").join(&session).join("events.jsonl");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !reads::absent_or_read(&events).contains("It is running.") && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    wire.send(&serde_json::json!({"type":if kill_session { "kill" } else { "end" },"session_id":session}).to_string());
    let deadline = Instant::now() + Duration::from_secs(20);
    while !reads::absent_or_read(&events).contains("session_end") && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    std::thread::sleep(Duration::from_secs(1));
    let ended = reads::absent_or_read(&events).contains("session_end");
    let after_the_end = left.iter().filter(|pid| alive(**pid)).count();
    daemon.stop();
    let deadline = Instant::now() + Duration::from_secs(8);
    while left.iter().any(|pid| alive(*pid)) && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    let after_the_stop = left.iter().filter(|pid| alive(**pid)).copied().collect::<Vec<_>>();
    for pid in processes_running(&tree.project(), b"4245") { let _ = std::process::Command::new("kill").args(["-KILL", &pid.to_string()]).status(); }
    let _ = std::fs::remove_dir_all(&tree.root);
    eprintln!("background job end: left={left:?} ended={ended} alive_after_end={after_the_end} alive_after_stop={after_the_stop:?}");
    assert_eq!(left.len(), 1, "the background job did not leave its `sleep 4245` running, so nothing was measured");
    assert!(ended, "the session did not end normally, so the end was not measured");
    assert_eq!(after_the_end, usize::from(background && !kill_session), "what a background job left running was ended with the session that started it, though a job outlives a session that ends normally");
    assert!(after_the_stop.is_empty(), "{THE_RULE}; what a background job left running outlived the daemon stop: {after_the_stop:?}");
}

#[test]
fn a_daemonized_background_job_outlives_normal_end_but_not_daemon_stop() { detached_job_case(true, false); }

#[test]
fn a_daemonized_background_job_does_not_outlive_session_kill() { detached_job_case(true, true); }

#[test]
fn a_daemonized_foreground_stray_is_stopped_when_its_call_returns() {
    let tree = Tree::new("detached-stray");
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({"command": "setsid sh -c 'touch detached; exec sleep 4245' </dev/null >/dev/null 2>&1 & while [ ! -e detached ]; do sleep 0.01; done; echo ready"}).to_string()),
        Reply::text("It is running."),
    ]);
    tree.configure(&provider.base_url());
    let mut daemon = RunningDaemon::start(&tree);
    let mut wire = Wire::open(&tree.socket());
    wire.send(&serde_json::json!({"type":"session.start", "project_path":tree.project(),"model":"test/model","detach":false}).to_string());
    let started = wire.wait_for(|frame| frame["type"] == "attached" || frame["data"]["session_id"].is_string(), Duration::from_secs(20)).unwrap();
    let session = started.get("session_id").or_else(|| started.get("data").and_then(|data| data.get("session_id"))).and_then(|id| id.as_str()).unwrap().to_string();
    wire.send(&serde_json::json!({"type":"input","session_id":session,"text":"start it"}).to_string());
    let request = wire.wait_for(|frame| frame["type"] == "perm.request", Duration::from_secs(20)).unwrap();
    wire.send(&serde_json::json!({"type":"perm.decide","session_id":session,"call_id":request["call_id"],"answer":"y"}).to_string());
    let events = tree.home().join("sessions").join(&session).join("events.jsonl");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !reads::absent_or_read(&events).contains("It is running.") && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    let answered = reads::absent_or_read(&events)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|event| event["type"] == "tool_result" && event["payload"]["tool"] == "Bash");
    let left = processes_running(&tree.project(), b"4245");
    daemon.stop();
    for pid in processes_running(&tree.project(), b"4245") { let _ = std::process::Command::new("kill").args(["-KILL", &pid.to_string()]).status(); }
    let _ = std::fs::remove_dir_all(&tree.root);
    let answered = answered.expect("the call never answered");
    assert_eq!(answered["payload"]["success"], false, "a call that left work running was reported as done: {answered}");
    assert!(answered["payload"]["error"].as_str().is_some_and(|why| why.contains("background: true")), "{answered}");
    assert!(left.is_empty(), "what the foreground call left running was still running after it answered: {left:?}");
}

#[test]
fn completed_session_kill_case() {
    let background = true;
    let kill_session = false;
    let tree = Tree::new(if background { "detached-job" } else { "detached-stray" });
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &{ let mut call = serde_json::json!({"command": "sleep 4245 </dev/null >/dev/null 2>&1 & echo ready", "background": background}); if background { call["canary"] = serde_json::json!({"expected_sec": 60}); } call }.to_string()),
        Reply::text("It is running."),
    ]);
    tree.configure(&provider.base_url());
    let mut daemon = RunningDaemon::start(&tree);
    let mut wire = Wire::open(&tree.socket());
    wire.send(&serde_json::json!({"type":"session.start", "project_path":tree.project(),"model":"test/model","detach":false}).to_string());
    let started = wire.wait_for(|frame| frame["type"] == "attached" || frame["data"]["session_id"].is_string(), Duration::from_secs(20)).unwrap();
    let session = started.get("session_id").or_else(|| started.get("data").and_then(|data| data.get("session_id"))).and_then(|id| id.as_str()).unwrap().to_string();
    wire.send(&serde_json::json!({"type":"input","session_id":session,"text":"start it"}).to_string());
    let request = wire.wait_for(|frame| frame["type"] == "perm.request", Duration::from_secs(20)).unwrap();
    wire.send(&serde_json::json!({"type":"perm.decide","session_id":session,"call_id":request["call_id"],"answer":"y"}).to_string());
    let deadline = Instant::now() + Duration::from_secs(20);
    let left = loop {
        let found = processes_running(&tree.project(), b"4245");
        if !found.is_empty() || Instant::now() >= deadline { break found; }
        std::thread::sleep(Duration::from_millis(20));
    };
    let events = tree.home().join("sessions").join(&session).join("events.jsonl");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !reads::absent_or_read(&events).contains("It is running.") && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    wire.send(&serde_json::json!({"type":if kill_session { "kill" } else { "end" },"session_id":session}).to_string());
    let deadline = Instant::now() + Duration::from_secs(20);
    while !reads::absent_or_read(&events).contains("session_end") && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    std::thread::sleep(Duration::from_secs(1));
    let ended = reads::absent_or_read(&events).contains("session_end");
    let after_the_end = left.iter().filter(|pid| alive(**pid)).count();
    let mut kill_wire = Wire::open(&tree.socket());
    kill_wire.send(&serde_json::json!({"type":"kill","session_id":session,"force":true}).to_string());
    let kill_reply = kill_wire.wait_for(|frame| frame["data"]["killed"] == session || frame["type"] == "error", Duration::from_secs(20));
    let deadline = Instant::now() + Duration::from_secs(8);
    while left.iter().any(|pid| alive(*pid)) && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    let after_completed_kill = left.iter().filter(|pid| alive(**pid)).count();
    daemon.stop();
    let deadline = Instant::now() + Duration::from_secs(8);
    while left.iter().any(|pid| alive(*pid)) && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    let after_the_stop = left.iter().filter(|pid| alive(**pid)).copied().collect::<Vec<_>>();
    for pid in processes_running(&tree.project(), b"4245") { let _ = std::process::Command::new("kill").args(["-KILL", &pid.to_string()]).status(); }
    let _ = std::fs::remove_dir_all(&tree.root);
    eprintln!("background job end: left={left:?} ended={ended} alive_after_end={after_the_end} alive_after_stop={after_the_stop:?}");
    assert_eq!(left.len(), 1, "the background job did not leave its `sleep 4245` running, so nothing was measured");
    assert!(ended, "the session did not end normally, so the end was not measured");
    assert_eq!(after_the_end, usize::from(background && !kill_session), "what a background job left running was ended with the session that started it, though a job outlives a session that ends normally");
    eprintln!("completed-session kill RPC: reply={kill_reply:?} alive_after_kill={after_completed_kill}");
    assert!(kill_reply.as_ref().is_some_and(|frame| frame["data"]["killed"] == session), "kill RPC did not succeed: {kill_reply:?}");
    assert_eq!(after_completed_kill, 0, "completed-session kill RPC left the session child alive");
    assert!(after_the_stop.is_empty(), "{THE_RULE}; what a background job left running outlived the daemon stop: {after_the_stop:?}");
}

struct ObservedToolProcesses(Vec<(i32, u64)>, Vec<PathBuf>);

impl Drop for ObservedToolProcesses {
    fn drop(&mut self) {
        for (pid, started) in &self.0 {
            if observed_start(*pid) == Some(*started) {
                // SAFETY: this PID still names the tool lifetime observed before the owned daemon died.
                unsafe { libc::kill(*pid, libc::SIGKILL); }
            }
        }
        let until = Instant::now() + Duration::from_secs(2);
        while self.0.iter().any(|(pid, started)| observed_start(*pid) == Some(*started) && processes::alive(*pid)) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        for path in &self.1 {
            let until = Instant::now() + Duration::from_secs(2);
            loop {
                match std::fs::remove_dir(path) {
                    Ok(()) => break,
                    Err(why) if why.kind() == std::io::ErrorKind::NotFound => break,
                    Err(why) if Instant::now() >= until => { eprintln!("the fixture could not remove its recorded cgroup {}: {why}", path.display()); break; }
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        }
    }
}

fn observed_start(pid: i32) -> Option<u64> {
    let stat = String::from_utf8(reads::a_process_file(Path::new(&format!("/proc/{pid}/stat")))?).ok()?;
    stat.rsplit_once(") ")?.1.split_whitespace().nth(19)?.parse().ok()
}

#[test]
fn tools_left_by_a_killed_daemon_are_stopped_or_named_on_the_next_start() {
    crash_recovery(false);
}

#[test]
fn a_recorded_cgroup_from_a_killed_daemon_is_reaped_on_the_next_start() {
    if resolute::sandbox::cgroup::delegation().is_none() {
        enforcement::stood_down("cgroup half of daemon crash recovery", Some("this host has no writable delegated cgroup"), "crates/resolute/ops/verify-daemon-crash-recovery-in-container.sh");
        return;
    }
    crash_recovery(true);
}

#[test]
fn a_completed_tool_has_no_recovery_warning_on_restart() {
    completed_tool_recovery(false);
}

#[test]
fn a_completed_cgroup_tool_has_no_recovery_warning_on_restart() {
    if resolute::sandbox::cgroup::delegation().is_none() {
        enforcement::stood_down("cgroup half of completed-tool recovery", Some("this host has no writable delegated cgroup"), "crates/resolute/ops/verify-daemon-crash-recovery-in-container.sh with RESOLUTE_RECOVERY_GATE=a_completed_cgroup_tool_has_no_recovery_warning");
        return;
    }
    completed_tool_recovery(true);
}

fn completed_tool_recovery(require_cgroup: bool) {
    let tree = Tree::new("completed-tool-restart");
    let _scratch = processes::FixtureRoot(tree.root.clone());
    let provider = FakeProvider::start(vec![Reply::tool("Bash", r#"{"command":"sleep 0.3"}"#), Reply::text("Finished.")]);
    tree.configure(&provider.base_url());
    let mut daemon = RunningDaemon::start(&tree);
    let mut wire = Wire::open(&tree.socket());
    wire.send(&serde_json::json!({"type":"session.start", "project_path":tree.project(), "model":"test/model", "detach":false}).to_string());
    let started = wire.wait_for(|frame| frame["type"] == "reply" || frame["type"] == "attached", Duration::from_secs(20)).unwrap();
    let id = started.get("session_id").or_else(|| started.get("data").and_then(|data| data.get("session_id"))).and_then(serde_json::Value::as_str).unwrap().to_string();
    wire.send(&serde_json::json!({"type":"input", "session_id":id, "text":"go"}).to_string());
    let request = wire.wait_for(|frame| frame["type"] == "perm.request", Duration::from_secs(20)).expect("the completed tool never reached its permission gate");
    wire.send(&serde_json::json!({"type":"perm.decide", "session_id":id, "call_id":request["call_id"], "answer":"y"}).to_string());
    let events = tree.home().join("sessions").join(&id).join("events.jsonl");
    let records = tree.home().join("tool-lifetimes");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut recorded_groups = Vec::new();
    while Instant::now() < deadline {
        for entry in reads::absent_or_list(&records) {
            let raw = reads::absent_or_read_bytes(&entry.path());
            if let Ok(record) = serde_json::from_slice::<serde_json::Value>(&raw)
                && let Some(path) = record["group"]["path"].as_str() {
                    recorded_groups.push(PathBuf::from(path));
                }
        }
        if reads::absent_or_read(&events).contains("Finished.") && reads::absent_or_list(&records).is_empty() { break; }
        std::thread::sleep(Duration::from_millis(20));
    }
    recorded_groups.sort();
    recorded_groups.dedup();
    let event_body = reads::absent_or_read(&events);
    let finished = event_body.contains("Finished.");
    let succeeded = event_body.lines().filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok()).any(|event| event["type"] == "tool_result" && event["payload"]["tool"] == "Bash" && event["payload"]["success"] == true);
    let remaining = reads::absent_or_list(&records).len();
    daemon.stop();
    let mut next = RunningDaemon::start(&tree);
    next.stop();
    let log = tree.daemon_log();
    assert!(finished && succeeded, "the tool did not complete successfully: {event_body}\n{log}");
    if require_cgroup {
        assert!(!recorded_groups.is_empty(), "the completed tool recorded no real cgroup");
        assert!(recorded_groups.iter().all(|path| !path.exists()), "the completed tool left a real cgroup behind: {recorded_groups:?}");
        eprintln!("completed tool cgroups measured and removed: {recorded_groups:?}");
    }
    assert_eq!(remaining, 0, "a normally completed tool retained recovery records before restart: {log}");
    assert!(!log.contains("Recorded tool cgroup") && !log.contains("Tool recovery record") && !log.contains("A tool the stopped daemon"), "a normal tool completion produced a recovery warning: {log}");
}

fn crash_recovery(require_cgroup: bool) {
    let tree = Tree::new("killed-daemon-tools");
    let _scratch = processes::FixtureRoot(tree.root.clone());
    let provider = FakeProvider::start(vec![Reply::tool("Bash", r#"{"command":"sleep 300 & exec sleep 300"}"#), Reply::text("Finished.")]);
    tree.configure(&provider.base_url());
    let mut daemon = RunningDaemon::start(&tree);
    let mut wire = Wire::open(&tree.socket());
    wire.send(&serde_json::json!({"type":"session.start", "project_path":tree.project(), "model":"test/model", "detach":false}).to_string());
    let started = wire.wait_for(|frame| frame["type"] == "reply" || frame["type"] == "attached", Duration::from_secs(20)).unwrap();
    let id = started.get("session_id").or_else(|| started.get("data").and_then(|data| data.get("session_id"))).and_then(serde_json::Value::as_str).unwrap();
    wire.send(&serde_json::json!({"type":"input", "session_id":id, "text":"go"}).to_string());
    let request = wire.wait_for(|frame| frame["type"] == "perm.request", Duration::from_secs(20)).expect("the tool never reached its permission gate");
    wire.send(&serde_json::json!({"type":"perm.decide", "session_id":id, "call_id":request["call_id"], "answer":"y"}).to_string());
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut observed = loop {
        let tools: Vec<_> = processes::descendants_of(daemon.pid() as i32, Path::new("/proc")).into_iter().filter(|(pid, _)| comm_of(*pid as u32) == "sleep").collect();
        if tools.len() >= 2 { break ObservedToolProcesses(tools, Vec::new()); }
        assert!(Instant::now() < deadline, "the daemon did not run the sleeping tool and its child: {}", tree.daemon_log());
        std::thread::sleep(Duration::from_millis(25));
    };
    let groups: Vec<PathBuf> = reads::absent_or_list(&tree.home().join("tool-lifetimes")).into_iter().map(|entry| reads::absent_or_read_bytes(&entry.path())).filter_map(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok()).filter_map(|record| record["group"]["path"].as_str().map(PathBuf::from)).collect();
    observed.1 = groups.clone();
    if require_cgroup { assert!(!groups.is_empty(), "the tool did not record its real cgroup"); }
    let old_pid = daemon.pid();
    daemon.held.kill().unwrap();
    daemon.held.wait().unwrap();
    let reuses_pid = require_cgroup && std::process::id() == 1;
    if reuses_pid {
        std::fs::remove_file(tree.home().join("resolute.pid")).expect("the stopped fixture's stale PID file could not be cleared for the reuse control");
        std::fs::write("/proc/sys/kernel/ns_last_pid", (old_pid - 1).to_string()).expect("the private PID namespace could not prepare the reuse control");
    }
    let mut next = RunningDaemon::start(&tree);
    if reuses_pid {
        assert_eq!(next.pid(), old_pid, "the private PID namespace did not actually reuse the departed daemon's PID");
        eprintln!("actual daemon PID reuse measured: old={old_pid} next={}", next.pid());
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let outcome = loop {
        let log = tree.daemon_log();
        let unhandled: Vec<_> = observed.0.iter().filter(|(pid, started)| observed_start(*pid) == Some(*started) && processes::alive(*pid) && !log.contains(&format!("pid {pid},"))).map(|(pid, _)| *pid).collect();
        if unhandled.is_empty() || Instant::now() >= deadline { break (unhandled, log); }
        std::thread::sleep(Duration::from_millis(25));
    };
    let remaining_groups: Vec<_> = groups.iter().filter(|path| path.exists()).collect();
    next.stop();
    if require_cgroup { assert!(remaining_groups.is_empty(), "the next start left recorded cgroups: {remaining_groups:?}\n{}", outcome.1); }
    assert!(outcome.0.is_empty(), "the next daemon left live tools without naming them: {:?}\n{}", outcome.0, outcome.1);
}

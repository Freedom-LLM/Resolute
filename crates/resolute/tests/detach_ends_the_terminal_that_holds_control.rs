use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Rig {
    root: PathBuf,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-detach-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::write(
            root.join("home/config.toml"),
            "[daemon]\nshutdown_grace_secs = 1\n",
        )
        .unwrap();
        Rig { root }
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

    fn start_daemon(&self) -> Owned {
        let daemon = Owned::adopt(
            Command::new(BIN)
                .args(["daemon", "start"])
                .current_dir(self.project())
                .env("RESOLUTE_HOME", self.home())
                .env("NO_COLOR", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("the daemon did not start"),
        );
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if UnixStream::connect(self.socket()).is_ok() {
                return daemon;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the daemon never bound {}", self.socket().display());
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        process_guard::stop_daemon(&self.home());
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Conn {
    write: UnixStream,
    read: BufReader<UnixStream>,
}

impl Conn {
    fn open(path: &std::path::Path) -> Conn {
        let deadline = Instant::now() + Duration::from_secs(20);
        let stream = loop {
            match UnixStream::connect(path) {
                Ok(stream) => break stream,
                Err(err) if Instant::now() < deadline => {
                    let _ = err;
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(err) => panic!(
                    "cannot reach the daemon socket at {}: {err}",
                    path.display()
                ),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        Conn {
            read: BufReader::new(stream.try_clone().unwrap()),
            write: stream,
        }
    }

    fn send(&mut self, frame: Value) {
        writeln!(self.write, "{frame}").expect("cannot write to the daemon socket");
        self.write.flush().unwrap();
    }

    fn next_frame(&mut self) -> Option<Value> {
        let mut line = String::new();
        match self.read.read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => serde_json::from_str(line.trim()).ok(),
        }
    }

    fn frame_of_type(&mut self, kind: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            let Some(frame) = self.next_frame() else {
                panic!("the daemon closed the connection before sending a `{kind}`");
            };
            if frame["type"] == kind {
                return frame;
            }
        }
        panic!("no `{kind}` frame arrived");
    }
}

fn start_session(rig: &Rig, owner: &mut Conn) -> String {
    owner.send(json!({
        "type": "session.start",
        "project_path": rig.project().display().to_string(),
        "model": "",
        "detach": false,
    }));
    let reply = owner.frame_of_type("reply");
    reply["data"]["session_id"]
        .as_str()
        .expect("the daemon named the session it started")
        .to_string()
}

#[test]
fn detach_from_another_shell_ends_the_terminal_that_holds_control() {
    let rig = Rig::new("handover");
    let daemon = rig.start_daemon();

    let mut owner = Conn::open(&rig.socket());
    let session = start_session(&rig, &mut owner);

    let mut watcher = Conn::open(&rig.socket());
    watcher.send(json!({
        "type": "session.attach",
        "session_id": session,
        "view": "rendered",
        "cols": 80,
        "rows": 24,
    }));
    watcher.frame_of_type("attached");

    let mut control = Conn::open(&rig.socket());
    control.send(json!({"type": "detach", "session_id": session}));
    let closed = control.frame_of_type("closed");
    assert_eq!(closed["state"], "detached", "{closed}");
    assert_eq!(
        closed["reason"], "the terminal that held control was detached",
        "the sender was told it was the one detached: {closed}"
    );

    let told = owner.frame_of_type("closed");
    assert_eq!(
        told["reason"], "detached from another shell",
        "the terminal that lost control was told nothing, so it types into a frozen \
         screen: {told}"
    );

    let promoted = watcher.frame_of_type("attached");
    assert_eq!(
        promoted["role"], "interactive",
        "the terminal that was watching did not take control: {promoted}"
    );

    owner.send(json!({"type": "detach", "session_id": session}));
    let stale = owner.frame_of_type("closed");
    assert_eq!(
        stale["reason"], "no terminal was attached",
        "a terminal already detached by somebody else was told it detached the one that \
         took its place: {stale}"
    );

    control.send(json!({"type": "detach", "session_id": session}));
    let second = control.frame_of_type("closed");
    assert_eq!(
        second["reason"], "the terminal that held control was detached",
        "the second detach did not find the promoted terminal: {second}"
    );
    watcher.frame_of_type("closed");

    control.send(json!({"type": "detach", "session_id": session}));
    let empty = control.frame_of_type("closed");
    assert_eq!(
        empty["reason"], "no terminal was attached",
        "detaching a session with no terminal attached claimed one was: {empty}"
    );

    daemon.stop();
}

#[test]
fn a_terminal_detaching_itself_leaves_the_others_where_they_are() {
    let rig = Rig::new("self");
    let daemon = rig.start_daemon();

    let mut owner = Conn::open(&rig.socket());
    let session = start_session(&rig, &mut owner);

    let mut watcher = Conn::open(&rig.socket());
    watcher.send(json!({
        "type": "session.attach",
        "session_id": session,
        "view": "rendered",
        "cols": 80,
        "rows": 24,
    }));
    watcher.frame_of_type("attached");

    watcher.send(json!({"type": "detach", "session_id": session}));
    let closed = watcher.frame_of_type("closed");
    assert_eq!(
        closed["reason"], "client disconnected",
        "a terminal detaching itself was told somebody else did it: {closed}"
    );

    owner.send(json!({"type": "status", "session_id": session}));
    let status = owner.frame_of_type("reply");
    assert_ne!(
        status["data"]["state"], "detached",
        "a watcher leaving evicted the terminal holding control: {status}"
    );

    daemon.stop();
}

#[test]
fn a_connection_that_never_attached_can_neither_key_nor_input_into_a_session() {
    let rig = Rig::new("typing");
    let daemon = rig.start_daemon();

    let mut owner = Conn::open(&rig.socket());
    let session = start_session(&rig, &mut owner);

    let mut control = Conn::open(&rig.socket());
    control.send(json!({
        "type": "keys",
        "session_id": session,
        "bytes": "71",
    }));
    let refusal = control.frame_of_type("error");
    assert_eq!(
        refusal["message"],
        resolute::daemon::conn::NOT_ATTACHED,
        "a connection holding no attachment reached the interactive terminal's input: \
         {refusal}"
    );

    control.send(json!({
        "type": "input",
        "session_id": session,
        "text": "typed by a connection that never attached",
    }));
    let refused_input = control.frame_of_type("error");
    assert_eq!(
        refused_input["message"],
        resolute::daemon::conn::NOT_ATTACHED,
        "a connection holding no attachment submitted a turn: {refused_input}"
    );

    daemon.stop();
}

#[test]
fn an_interrupt_from_the_terminal_holding_control_hands_it_to_one_that_is_watching() {
    let rig = Rig::new("interrupt");
    let daemon = rig.start_daemon();

    let mut creator = Conn::open(&rig.socket());
    let session = start_session(&rig, &mut creator);
    drop(creator);
    let mut owner = Conn::open(&rig.socket());
    owner.send(json!({"type":"session.attach","session_id":session,"view":"rendered","cols":80,"rows":24}));
    owner.frame_of_type("attached");

    let mut watcher = Conn::open(&rig.socket());
    watcher.send(json!({
        "type": "session.attach",
        "session_id": session,
        "view": "rendered",
        "cols": 80,
        "rows": 24,
    }));
    let attached = watcher.frame_of_type("attached");
    assert_eq!(
        attached["role"], "read_only",
        "the second terminal was not read-only, so there is no handover to make: {attached}"
    );

    owner.send(json!({
        "type": "keys",
        "session_id": session,
        "bytes": "03",
    }));

    let promoted = watcher.frame_of_type("attached");
    assert_eq!(
        promoted["role"], "interactive",
        "a terminal that was watching was not given control when the one holding it \
         pressed the interrupt: {promoted}"
    );

    let closed = owner.frame_of_type("closed");
    assert!(
        closed["reason"].as_str().is_some_and(|reason| reason.contains("handed interactive control")),
        "the terminal that handed control over was not told on its own connection: {closed}"
    );
    assert!(
        matches!(closed["state"].as_str(), Some("running" | "waiting_user_input")),
        "the session itself stopped when one of its terminals handed control over: {closed}"
    );

    watcher.send(json!({"type": "status", "session_id": session}));
    let status = watcher.frame_of_type("reply");
    assert_ne!(
        status["data"]["state"], "detached",
        "the session went with the terminal that left it, and another was watching: {status}"
    );

    daemon.stop();
}

#[test]
fn a_watching_terminal_is_told_once_that_what_it_types_is_not_sent() {
    let rig = Rig::new("watcher-types");
    let daemon = rig.start_daemon();
    let mut owner = Conn::open(&rig.socket());
    let session = start_session(&rig, &mut owner);
    let mut watcher = Conn::open(&rig.socket());
    watcher.send(json!({
        "type": "session.attach",
        "session_id": session,
        "view": "rendered",
        "cols": 80,
        "rows": 24,
    }));
    let attached = watcher.frame_of_type("attached");
    assert_eq!(attached["role"], "read_only", "the control failed: the second terminal holds control: {attached}");
    for key in ["61", "62"] {
        watcher.send(json!({"type": "keys", "session_id": session, "bytes": key}));
    }
    watcher.send(json!({"type": "status", "session_id": session}));
    let mut notices = Vec::new();
    while let Some(frame) = watcher.next_frame() {
        if frame["type"] == "notice" {
            notices.push(frame["message"].as_str().unwrap_or_default().to_string());
        }
        if frame["type"] == "reply" {
            break;
        }
    }
    daemon.stop();
    assert_eq!(notices.len(), 1, "a watching terminal's keys were dropped without a word, or it was told on every key: {notices:?}");
    assert!(notices[0].contains("not sent") && notices[0].contains("resolute detach"), "{notices:?}");
}

#[test]
fn ctrl_c_in_a_watching_terminal_lets_that_terminal_go_and_leaves_control_where_it_was() {
    let rig = Rig::new("watcher-ctrl-c");
    let daemon = rig.start_daemon();
    let mut owner = Conn::open(&rig.socket());
    let session = start_session(&rig, &mut owner);
    let mut watcher = Conn::open(&rig.socket());
    watcher.send(json!({
        "type": "session.attach",
        "session_id": session,
        "view": "rendered",
        "cols": 80,
        "rows": 24,
    }));
    let attached = watcher.frame_of_type("attached");
    assert_eq!(attached["role"], "read_only", "the control failed: the second terminal holds control: {attached}");
    watcher.send(json!({"type": "keys", "session_id": session, "bytes": "03"}));
    let closed = watcher.frame_of_type("closed");
    owner.send(json!({"type": "status", "session_id": session}));
    let status = owner.frame_of_type("reply");
    daemon.stop();
    assert!(
        closed["reason"].as_str().is_some_and(|said| said.contains("watching terminal")),
        "a watching terminal's Ctrl-C did not let it go: {closed}"
    );
    assert_ne!(status["data"]["state"], "detached", "the watcher's Ctrl-C took the session from the terminal holding it: {status}");
}

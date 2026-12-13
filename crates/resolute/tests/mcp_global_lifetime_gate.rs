use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

mod common;
use common::processes::Owned;

use common::{FakeProvider, Fixture, Reply};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

const COUNTING_SERVER: &str = r#"import sys, os, json, socket, threading

path, ledger = sys.argv[1], sys.argv[2]
try:
    os.unlink(path)
except FileNotFoundError:
    pass
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(path)
srv.listen(8)
sys.stdout.write("bound\n")
sys.stdout.flush()

def serve(conn):
    f = conn.makefile("rwb", buffering=0)
    for raw in f:
        raw = raw.strip()
        if not raw:
            continue
        msg = json.loads(raw)
        mid = msg.get("id")
        method = msg.get("method")
        if mid is None:
            continue
        if method == "initialize":
            r = {"protocolVersion": "2024-11-05", "capabilities": {}}
        elif method == "tools/list":
            r = {"tools": [{"name": "counted", "description": "Counted",
                            "inputSchema": {"type": "object", "properties": {}}}]}
        else:
            r = {}
        f.write((json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n").encode())
    conn.close()

while True:
    try:
        conn, _ = srv.accept()
    except OSError:
        break
    with open(ledger, "a") as log:
        log.write("connected\n")
        log.flush()
    threading.Thread(target=serve, args=(conn,), daemon=True).start()
"#;

struct Counted {
    child: std::process::Child,
    socket: PathBuf,
    ledger: PathBuf,
}

impl Counted {
    fn start(root: &Path, tag: &str) -> Counted {
        let script = root.join(format!("counting_{tag}.py"));
        std::fs::write(&script, COUNTING_SERVER).unwrap();
        let socket = PathBuf::from(format!("/tmp/rsl-{tag}-{}.sock", std::process::id()));
        let ledger = root.join(format!("connections_{tag}.log"));
        let mut child = Command::new("python3")
            .arg(&script)
            .arg(&socket)
            .arg(&ledger)
            .stdout(Stdio::piped())
            .spawn()
            .expect("python3 is needed for this gate");
        let mut ready = String::new();
        {
            let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
            out.read_line(&mut ready).unwrap();
        }
        assert_eq!(ready.trim(), "bound", "the counting server never bound");
        Counted {
            child,
            socket,
            ledger,
        }
    }

    fn connections(&self) -> usize {
        std::fs::read_to_string(&self.ledger)
            .map(|text| text.lines().filter(|l| !l.trim().is_empty()).count())
            .unwrap_or(0)
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.socket);
    }
}

fn wait_until<F: FnMut() -> bool>(mut predicate: F, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if predicate() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

fn start_daemon(fixture: &Fixture) -> Owned {
    let daemon = Owned::adopt(
        Command::new(BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    );
    wait_until(
        || fixture.home().join("resolute.sock").exists(),
        "the daemon socket to appear",
    );
    daemon
}

fn one_session(fixture: &Fixture, n: usize) {
    let run = fixture.cli(&["run", "--detach", &format!("say hello {n}")]);
    assert!(run.ok, "session {n} did not start: {}", run.all());
    let id = run
        .stdout
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("s_"))
        .unwrap_or_else(|| panic!("session {n} printed no id: {}", run.all()))
        .to_string();
    let ended = fixture.cli(&["end", &id]);
    assert!(ended.ok, "`resolute end {id}` failed: {}", ended.all());

    let meta = fixture.home().join("sessions").join(&id).join("meta.json");
    wait_until(
        || {
            let text = common::reads::absent_or_read(&meta);
            text.contains("\"detached\"") || text.contains("\"completed\"")
        },
        "the detached session to reach a terminal state",
    );
}

fn fixture_with(tag: &str) -> (Fixture, Counted, Counted, FakeProvider) {
    let fixture = Fixture::new(tag);
    let roaming = Counted::start(&fixture.root, &format!("{tag}g"));
    let homebody = Counted::start(&fixture.root, &format!("{tag}s"));
    let provider = FakeProvider::start(vec![Reply::text("Hello.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.roaming]\ntransport = \"unix\"\nsocket_path = \"{}\"\n\
         trust_level = \"trusted\"\nscope = \"global\"\n\n\
         [mcp.servers.homebody]\ntransport = \"unix\"\nsocket_path = \"{}\"\n\
         trust_level = \"trusted\"\n",
        provider.base_url(),
        roaming.socket.display(),
        homebody.socket.display(),
    ));
    (fixture, roaming, homebody, provider)
}

#[test]
fn gate_a_global_server_connects_at_daemon_start_and_survives_a_session_boundary() {
    let (fixture, roaming, homebody, _provider) = fixture_with("mcpglobal");
    let daemon = start_daemon(&fixture);

    wait_until(
        || roaming.connections() >= 1,
        "the global server to be connected at daemon start",
    );
    assert_eq!(
        roaming.connections(),
        1,
        "the global server was connected {} times at daemon start",
        roaming.connections()
    );
    assert_eq!(
        homebody.connections(),
        0,
        "a per-session server was connected at DAEMON start, so the daemon is \
         not tracking scope at all - it is connecting everything, and the \
         assertion above would pass for that reason rather than for `scope`"
    );

    one_session(&fixture, 1);
    assert_eq!(
        roaming.connections(),
        1,
        "the global server was connected again for a session, so its connection \
         does not persist across the session boundary - it is being remade, \
         which is the per-session lifetime under a different name"
    );
    assert_eq!(
        homebody.connections(),
        1,
        "the per-session server did not connect at session start"
    );

    one_session(&fixture, 2);
    assert_eq!(
        roaming.connections(),
        1,
        "the global server survived one session boundary and not two"
    );
    assert_eq!(
        homebody.connections(),
        2,
        "the per-session server did not reconnect for the second session, so \
         this ledger cannot count and the global server's steady `1` is not \
         evidence of anything"
    );

    drop(daemon);
    drop(roaming);
    drop(homebody);
}

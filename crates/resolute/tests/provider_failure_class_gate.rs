#[path = "common/terminal.rs"]
mod operator_terminal;

#[path = "common/mcp.rs"]
mod mcp_client;
use mcp_client::Client;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-failclass-{tag}-{}-{}",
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
            "[daemon]\nshutdown_grace_secs = 1\n\n[mcp_server]\nenabled = true\n",
        )
        .unwrap();
        Fixture { root }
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

    fn mcp_socket(&self) -> PathBuf {
        self.home().join("mcp.sock")
    }

    fn cli_at_terminal(&self, args: &[&str]) -> (String, bool) {
        let (_leader, follower) = operator_terminal::a_terminal();
        self.cli_with_stdin(args, std::process::Stdio::from(follower))
    }

    fn cli_with_stdin(&self, args: &[&str], stdin: std::process::Stdio) -> (String, bool) {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1")
            .stdin(stdin)
            .output()
            .expect("the binary did not run");
        (
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            out.status.success(),
        )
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
        wait_until(|| self.socket().exists(), "the daemon socket");
        wait_until(|| self.mcp_socket().exists(), "the MCP socket");
        daemon
    }

    fn token(&self) -> String {
        let (text, ok) = self.cli_at_terminal(&["mcp", "server", "token", "generate"]);
        assert!(ok, "token generate failed: {text}");
        text.lines()
            .map(str::trim)
            .find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit()))
            .unwrap_or_else(|| panic!("no token in: {text:?}"))
            .to_string()
    }

    fn plant(&self, id: &str, lines: &[Value]) {
        let dir = self.home().join("sessions").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let body: Vec<String> = lines.iter().map(std::string::ToString::to_string).collect();
        std::fs::write(dir.join("events.jsonl"), format!("{}\n", body.join("\n"))).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn wait_until<F: Fn() -> bool>(predicate: F, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if predicate() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

fn event(seq: u64, kind: &str, payload: Value) -> Value {
    json!({
        "seq": seq,
        "ts": resolute::events::clock::iso8601(21_204_000),
        "session": "s_fail1234",
        "type": kind,
        "payload": payload,
    })
}

fn a_log() -> Vec<Value> {
    vec![event(
        0,
        "session_start",
        json!({"project_path": "/w", "model_id": "m", "config_snapshot": {}, "pid": 1}),
    )]
}

fn rig(tag: &str) -> (Fixture, Owned, Client) {
    let fixture = Fixture::new(tag);
    fixture.plant("s_fail1234", &a_log());
    let daemon = fixture.start_daemon();
    let token = fixture.token();
    let mut client = Client::connect_paced(&fixture.mcp_socket());
    let hello = client.call(
        "initialize",
        json!({"token": token, "clientInfo": {"name": "failure-class-gate"}}),
    );
    assert_eq!(
        hello["result"]["trust"], "operator",
        "the gate needs operator trust: {hello}"
    );
    (fixture, daemon, client)
}

const UNREADABLE: &str = "is there and cannot be read";

fn unreadable(fixture: &Fixture, whole_directory: bool) {
    use std::os::unix::fs::PermissionsExt;
    let dir = fixture.home().join("sessions").join("s_fail1234");
    let path = if whole_directory {
        dir
    } else {
        dir.join("events.jsonl")
    };
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000))
        .expect("the permissions are ours to set");
}

fn readable_again(fixture: &Fixture) {
    use std::os::unix::fs::PermissionsExt;
    let dir = fixture.home().join("sessions").join("s_fail1234");
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
}

fn export_to(dir: &std::path::Path) -> Value {
    json!({"session_id": "s_fail1234", "to": dir.join("out.jsonl").to_str().unwrap()})
}

fn calls() -> Vec<(&'static str, Value)> {
    vec![
        ("chronicle.run", json!({"session_id": "s_fail1234"})),
        (
            "chronicle.why",
            json!({"session_id": "s_fail1234", "seq": 0}),
        ),
        ("events.replay", json!({"session_id": "s_fail1234"})),
    ]
}

fn code_of(frame: &Value, what: &str) -> i64 {
    frame["error"]["code"]
        .as_i64()
        .unwrap_or_else(|| panic!("{what} did not fail at all: {frame}"))
}

fn refuses_as_the_machines_fault(client: &mut Client, method: &str, params: Value) {
    let frame = client.call(method, params);
    let code = code_of(&frame, method);
    assert_eq!(
        code,
        resolute::mcp::rpc::code::INTERNAL_ERROR,
        "`{method}` told the caller its arguments were wrong when the log exists \
         and cannot be read. No argument they can send will fix it: {frame}"
    );
    let message = frame["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(UNREADABLE),
        "`{method}` answered the right class from the wrong branch: the message \
         does not say the log is present, so this passes for any internal error \
         at all: {frame}"
    );
}

#[test]
fn a_log_that_cannot_be_read_is_not_the_callers_mistake() {
    let (fixture, daemon, mut client) = rig("unreadablefile");
    unreadable(&fixture, false);

    for (method, params) in calls() {
        refuses_as_the_machines_fault(&mut client, method, params);
    }
    readable_again(&fixture);
    drop(daemon);
}

#[test]
fn a_session_directory_that_cannot_be_examined_is_not_the_callers_mistake() {
    let (fixture, daemon, mut client) = rig("unreadabledir");
    unreadable(&fixture, true);

    for (method, params) in calls() {
        refuses_as_the_machines_fault(&mut client, method, params);
    }
    readable_again(&fixture);
    drop(daemon);
}

#[test]
fn an_export_of_a_log_that_cannot_be_examined_is_not_the_callers_mistake() {
    let (fixture, daemon, mut client) = rig("unreadableexport");
    let out = fixture.project();
    unreadable(&fixture, true);

    let frame = client.call("chronicle.export", export_to(&out));
    let code = code_of(&frame, "chronicle.export");
    readable_again(&fixture);
    assert_eq!(
        code,
        resolute::mcp::rpc::code::INTERNAL_ERROR,
        "`chronicle.export` said the session does not exist when its log is there \
         and cannot be examined: {frame}"
    );
    drop(daemon);
}

#[test]
fn an_export_of_a_session_that_does_not_exist_is_the_callers_mistake() {
    let (fixture, daemon, mut client) = rig("missingexport");
    let out = fixture.project();

    let frame = client.call(
        "chronicle.export",
        json!({"session_id": "s_nosuch0000", "to": out.join("o.jsonl").to_str().unwrap()}),
    );
    assert_eq!(
        code_of(&frame, "chronicle.export"),
        resolute::mcp::rpc::code::INVALID_PARAMS,
        "a session id the caller can correct was blamed on the machine: {frame}"
    );
    drop(daemon);
}

#[test]
fn a_session_that_does_not_exist_is_the_callers_mistake() {
    let (_fixture, daemon, mut client) = rig("missingsession");

    for (method, params) in [
        ("chronicle.run", json!({"session_id": "s_nosuch0000"})),
        (
            "chronicle.why",
            json!({"session_id": "s_nosuch0000", "seq": 0}),
        ),
        ("events.replay", json!({"session_id": "s_nosuch0000"})),
    ] {
        let frame = client.call(method, params);
        assert_eq!(
            code_of(&frame, method),
            resolute::mcp::rpc::code::INVALID_PARAMS,
            "`{method}` blamed the machine for a session id the caller can \
             correct: {frame}"
        );
    }
    drop(daemon);
}

#[test]
fn opening_the_prompt_library_is_not_the_callers_mistake() {
    use std::os::unix::fs::PermissionsExt;

    let (fixture, daemon, mut client) = rig("promptlibrary");

    let created = client.call(
        "prompt.create",
        json!({"name": "one", "category": "general", "body": "hello"}),
    );
    assert!(
        created.get("error").is_none(),
        "the gate needs a working library first: {created}"
    );
    let id = created["result"]["id"].clone();

    let missing = client.call("prompt.get", json!({"id": "999999"}));
    assert_eq!(
        code_of(&missing, "prompt.get"),
        resolute::mcp::rpc::code::INVALID_PARAMS,
        "a prompt id the caller can correct was blamed on the machine: {missing}"
    );

    let dir = fixture.home().join("prompts");
    assert!(
        dir.is_dir(),
        "the library is not where the gate looks: {dir:?}"
    );
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000))
        .expect("the library permissions are ours to set");

    for (method, params) in [
        ("prompt.get", json!({"id": id})),
        (
            "prompt.create",
            json!({"name": "two", "category": "g", "body": "b"}),
        ),
        ("prompt.update", json!({"id": id, "updated_at":0, "name": "three"})),
        ("prompt.delete", json!({"id": id, "updated_at":0})),
    ] {
        let frame = client.call(method, params);
        assert_eq!(
            code_of(&frame, method),
            resolute::mcp::rpc::code::INTERNAL_ERROR,
            "`{method}` told the caller its arguments were wrong when the prompt \
             library itself could not be opened: {frame}"
        );
    }

    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    drop(daemon);
}

fn is_the_callers_mistake(client: &mut Client, method: &str, params: Value, what: &str) {
    let frame = client.call(method, params);
    assert_eq!(
        code_of(&frame, method),
        resolute::mcp::rpc::code::INVALID_PARAMS,
        "`{method}` blamed the machine for {what}, which the caller can correct \
         by sending something else: {frame}"
    );
}

#[test]
fn a_project_path_that_is_not_there_is_the_callers_mistake() {
    let (fixture, daemon, mut client) = rig("badproject");
    let absent = fixture.project().join("no-such-directory");

    is_the_callers_mistake(
        &mut client,
        "session.start",
        json!({"project_path": absent.to_str().unwrap()}),
        "a project path that does not exist",
    );
    is_the_callers_mistake(
        &mut client,
        "memory.search",
        json!({"project_path": absent.to_str().unwrap(), "query": "x"}),
        "a project path that does not exist",
    );
    is_the_callers_mistake(
        &mut client,
        "memory.summary",
        json!({"project_path": absent.to_str().unwrap()}),
        "a project path that does not exist",
    );

    let a_file = fixture.project().join("a-file");
    std::fs::write(&a_file, "not a directory").expect("the fixture file is ours to write");
    is_the_callers_mistake(
        &mut client,
        "session.start",
        json!({"project_path": a_file.to_str().unwrap()}),
        "a project path that is a file",
    );
    drop(daemon);
}

#[test]
fn a_project_path_that_cannot_be_examined_is_not_the_callers_mistake() {
    use std::os::unix::fs::PermissionsExt;

    let (fixture, daemon, mut client) = rig("shutproject");
    let outer = fixture.project().join("outer");
    let inner = outer.join("inner");
    std::fs::create_dir_all(&inner).expect("the fixture directories are ours to make");
    std::fs::set_permissions(&outer, std::fs::Permissions::from_mode(0o000))
        .expect("the permissions are ours to set");

    let frame = client.call(
        "session.start",
        json!({"project_path": inner.to_str().unwrap()}),
    );
    let code = code_of(&frame, "session.start");
    let _ = std::fs::set_permissions(&outer, std::fs::Permissions::from_mode(0o700));
    assert_eq!(
        code,
        resolute::mcp::rpc::code::INTERNAL_ERROR,
        "`session.start` told the caller their project path was wrong when it \
         could not be examined at all: {frame}"
    );
    let said = frame["error"]["message"].as_str().unwrap_or_default();
    assert!(
        said.contains("Nothing sent with this call"),
        "the refusal does not tell an MCP caller the failure is not theirs to \
         fix, which is the only thing the class alone does not say: {frame}"
    );
    assert!(
        !said.contains("Whether the record"),
        "a project directory was described in the words written for a session \
         record: {frame}"
    );
    drop(daemon);
}

#[test]
fn arguments_that_are_not_an_object_are_the_callers_mistake() {
    let (_fixture, daemon, mut client) = rig("badarguments");

    let ok = client.call("tools/call", json!({"name": "session.list"}));
    assert!(
        ok.get("error").is_none(),
        "the call the gate measures against does not work at all: {ok}"
    );

    for shape in [json!("a string"), json!(7), json!(["a", "list"])] {
        let frame = client.call(
            "tools/call",
            json!({"name": "session.list", "arguments": shape.clone()}),
        );
        assert_eq!(
            code_of(&frame, "tools/call"),
            resolute::mcp::rpc::code::INVALID_PARAMS,
            "`arguments` sent as {shape} was silently read as none at all, so the \
             call ran on nothing instead of the caller being told: {frame}"
        );
        let said = frame["error"]["message"].as_str().unwrap_or_default();
        let named = resolute::tools::schema::type_name(&shape);
        assert!(
            said.contains(named),
            "the refusal does not name what was sent as `{named}`, so a caller \
             reading two refusals from one call gets two words for one shape: \
             {frame}"
        );
    }

    let empty = client.call(
        "tools/call",
        json!({"name": "session.list", "arguments": {}}),
    );
    assert!(
        empty.get("error").is_none(),
        "an empty object of arguments is a legitimate call and was refused: {empty}"
    );
    drop(daemon);
}

#[test]
fn a_project_with_no_scoreboard_is_the_callers_mistake() {
    let (fixture, daemon, mut client) = rig("noscoreboard");
    let root = fixture.project().to_str().unwrap().to_string();

    for method in ["scoreboard.get", "scoreboard.history"] {
        is_the_callers_mistake(
            &mut client,
            method,
            json!({"project_path": root}),
            "a project that keeps no scoreboard",
        );
    }
    drop(daemon);
}

#[test]
fn a_scoreboard_that_cannot_be_read_is_not_the_callers_mistake() {
    use std::os::unix::fs::PermissionsExt;

    let (fixture, daemon, mut client) = rig("shutscoreboard");
    let dir = fixture.project().join(".resolute");
    std::fs::create_dir_all(&dir).expect("the project directory is ours to make");
    let file = dir.join("project.toml");
    std::fs::write(&file, "name = \"x\"\n").expect("the project file is ours to write");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000))
        .expect("the permissions are ours to set");

    let root = fixture.project().to_str().unwrap().to_string();
    let frame = client.call("scoreboard.get", json!({"project_path": root}));
    let code = code_of(&frame, "scoreboard.get");
    let said = frame["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600));

    assert_eq!(
        code,
        resolute::mcp::rpc::code::INTERNAL_ERROR,
        "`scoreboard.get` told the caller their project path was wrong when the \
         scoreboard is there and cannot be read: {frame}"
    );
    assert!(
        said.contains("Nothing sent with this call"),
        "the refusal does not tell an MCP caller the failure is not theirs to \
         fix: {said}"
    );
    assert!(
        !said.contains("has no .resolute"),
        "a scoreboard that is present was described as one that is not there: \
         {said}"
    );
    drop(daemon);
}

#[test]
fn a_resource_read_the_caller_can_correct_is_the_callers_mistake() {
    let (_fixture, daemon, mut client) = rig("readresource");
    let missing_uri = client.call(
        "tool.read_resource",
        json!({"session_id": "s_nosuch0000", "server": "bravo"}),
    );
    assert_eq!(
        code_of(&missing_uri, "tool.read_resource"),
        resolute::mcp::rpc::code::INVALID_PARAMS,
        "a read with no uri was blamed on the machine: {missing_uri}"
    );
    let no_session = client.call(
        "tool.read_resource",
        json!({"session_id": "s_nosuch0000", "server": "bravo", "uri": "note://x"}),
    );
    assert_eq!(
        code_of(&no_session, "tool.read_resource"),
        resolute::mcp::rpc::code::INVALID_PARAMS,
        "a read in a session that is not running was blamed on the machine: {no_session}"
    );
    drop(daemon);
}

#[test]
fn a_session_that_is_not_running_is_the_callers_mistake_on_every_mode_call() {
    let (_fixture, daemon, mut client) = rig("nosuchsession");

    for (method, params) in [
        ("session.stop", json!({"session_id": "s_nosuch0000"})),
        ("session.status", json!({"session_id": "s_nosuch0000"})),
        ("mode.status", json!({"session_id": "s_nosuch0000"})),
        (
            "mode.activate",
            json!({"session_id": "s_nosuch0000", "mode": "sentinel"}),
        ),
        (
            "mode.deactivate",
            json!({"session_id": "s_nosuch0000", "mode": "sentinel"}),
        ),
    ] {
        let frame = client.call(method, params);
        assert_eq!(
            code_of(&frame, method),
            resolute::mcp::rpc::code::INVALID_PARAMS,
            "`{method}` blamed the machine for a session that is not running, which \
             the caller can correct and which its own message says: {frame}"
        );
        assert!(
            frame["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("is not running in this daemon"),
            "`{method}` answered the right class from somewhere else: {frame}"
        );
    }
    drop(daemon);
}

#[test]
fn a_session_record_that_cannot_be_examined_is_not_the_callers_mistake() {
    use std::os::unix::fs::PermissionsExt;

    let (fixture, daemon, mut client) = rig("unreadablemeta");
    let dir = fixture.home().join("sessions").join("s_fail1234");
    let meta = dir.join("meta.json");
    std::fs::write(&meta, "{}").expect("the record is ours to write");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000))
        .expect("the permissions are ours to set");

    let frames: Vec<(&str, Value)> = ["session.attach", "events.subscribe"]
        .iter()
        .map(|method| {
            (
                *method,
                client.call(method, json!({"session_id": "s_fail1234"})),
            )
        })
        .collect();
    readable_again(&fixture);

    for (method, frame) in frames {
        assert_eq!(
            code_of(&frame, method),
            resolute::mcp::rpc::code::INTERNAL_ERROR,
            "`{method}` told the caller the session does not exist when its record \
             is there and cannot be examined: {frame}"
        );
        assert!(
            frame["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("cannot be examined"),
            "`{method}` answered the right class and said the wrong thing: {frame}"
        );
    }
    drop(daemon);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Answer {
    CallersMistake,
    MachinesFault,
    NotApplicable,
}

use Answer::{CallersMistake, MachinesFault, NotApplicable};

struct Row {
    method: &'static str,
    bad_argument: Answer,
    absent_subject: Answer,
    unreadable_backing: Answer,
    driven: &'static [&'static str],
}

const TABLE: &[Row] = &[
    Row {
        method: "session.start",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: MachinesFault,
        driven: &["bad_argument", "absent_subject", "unreadable_backing"],
    },
    Row {
        method: "session.list",
        bad_argument: NotApplicable,
        absent_subject: NotApplicable,
        unreadable_backing: NotApplicable,
        driven: &[],
    },
    Row {
        method: "session.attach",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: MachinesFault,
        driven: &["absent_subject", "unreadable_backing"],
    },
    Row {
        method: "session.stop",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: NotApplicable,
        driven: &["absent_subject"],
    },
    Row {
        method: "session.status",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: NotApplicable,
        driven: &["absent_subject"],
    },
    Row {
        method: "tool.list",
        bad_argument: NotApplicable,
        absent_subject: NotApplicable,
        unreadable_backing: NotApplicable,
        driven: &[],
    },
    Row {
        method: "tool.call",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: NotApplicable,
        driven: &["bad_argument"],
    },
    Row {
        method: "tool.read_resource",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: NotApplicable,
        driven: &["bad_argument", "absent_subject"],
    },
    Row {
        method: "memory.search",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: MachinesFault,
        driven: &["absent_subject"],
    },
    Row {
        method: "memory.summary",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: MachinesFault,
        driven: &["absent_subject"],
    },
    Row {
        method: "mode.list",
        bad_argument: NotApplicable,
        absent_subject: NotApplicable,
        unreadable_backing: NotApplicable,
        driven: &[],
    },
    Row {
        method: "mode.activate",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: NotApplicable,
        driven: &["absent_subject"],
    },
    Row {
        method: "mode.deactivate",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: NotApplicable,
        driven: &["absent_subject"],
    },
    Row {
        method: "mode.status",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: NotApplicable,
        driven: &["absent_subject"],
    },
    Row {
        method: "chronicle.run",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: MachinesFault,
        driven: &["absent_subject", "unreadable_backing"],
    },
    Row {
        method: "chronicle.why",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: MachinesFault,
        driven: &["absent_subject", "unreadable_backing"],
    },
    Row {
        method: "chronicle.export",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: MachinesFault,
        driven: &["absent_subject", "unreadable_backing"],
    },
    Row {
        method: "events.subscribe",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: MachinesFault,
        driven: &["absent_subject", "unreadable_backing"],
    },
    Row {
        method: "events.replay",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: MachinesFault,
        driven: &["absent_subject", "unreadable_backing"],
    },
    Row {
        method: "scoreboard.get",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: MachinesFault,
        driven: &["absent_subject", "unreadable_backing"],
    },
    Row {
        method: "scoreboard.history",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: MachinesFault,
        driven: &["absent_subject"],
    },
    Row {
        method: "prompt.list",
        bad_argument: NotApplicable,
        absent_subject: NotApplicable,
        unreadable_backing: MachinesFault,
        driven: &[],
    },
    Row {
        method: "prompt.get",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: MachinesFault,
        driven: &["absent_subject", "unreadable_backing"],
    },
    Row {
        method: "prompt.create",
        bad_argument: CallersMistake,
        absent_subject: NotApplicable,
        unreadable_backing: MachinesFault,
        driven: &["unreadable_backing"],
    },
    Row {
        method: "prompt.update",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: MachinesFault,
        driven: &["unreadable_backing"],
    },
    Row {
        method: "prompt.delete",
        bad_argument: CallersMistake,
        absent_subject: CallersMistake,
        unreadable_backing: MachinesFault,
        driven: &["unreadable_backing"],
    },
];

fn dispatched_methods() -> Vec<String> {
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("mcp")
        .join("provider.rs");
    let text = std::fs::read_to_string(&source)
        .unwrap_or_else(|err| panic!("the provider is not where this gate looks: {err}"));
    let body = text
        .split_once("fn dispatch(")
        .expect("`dispatch` is where the methods are named")
        .1;
    let body = body
        .split_once("\n    }\n")
        .expect("the dispatch body is not shaped as this gate reads it")
        .0;

    let mut found: Vec<String> = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('"') else {
            continue;
        };
        let Some((name, tail)) = rest.split_once('"') else {
            continue;
        };
        if tail.trim_start().starts_with("=>") && name.contains('.') {
            found.push(name.to_string());
        }
    }
    assert!(
        found.len() > 20,
        "the walk read {} methods, so it is not reading the dispatch",
        found.len()
    );
    found
}

#[test]
fn every_dispatched_method_has_an_answer_for_all_three_conditions() {
    let dispatched = dispatched_methods();
    let answered: Vec<&str> = TABLE.iter().map(|row| row.method).collect();

    for method in &dispatched {
        assert!(
            answered.contains(&method.as_str()),
            "`{method}` is dispatched and this table does not say what it answers \
             for a malformed argument, a subject that is not there, or a backing \
             file that cannot be read. Add the row. A method with no such \
             condition gets `NotApplicable`, which is an answer; leaving it out \
             is not."
        );
    }

    for method in &answered {
        assert!(
            dispatched.iter().any(|d| d == method),
            "`{method}` has a row here and is not dispatched, so this table is \
             describing a method that no longer exists"
        );
    }
}

#[test]
fn no_row_is_unanswered_in_every_column() {
    for row in TABLE {
        let all_absent = row.bad_argument == NotApplicable
            && row.absent_subject == NotApplicable
            && row.unreadable_backing == NotApplicable;
        let takes_no_subject = matches!(row.method, "session.list" | "tool.list" | "mode.list");
        assert!(
            !all_absent || takes_no_subject,
            "`{}` answers nothing in any column, which is what a row looks like \
             when nobody has read the method rather than when the method has no \
             such condition",
            row.method
        );
    }
}

const UNDRIVEN_CEILING: usize = 27;

#[test]
fn the_number_of_cells_nobody_drives_never_rises() {
    let mut driven = 0;
    for row in TABLE {
        for column in row.driven {
            assert!(
                matches!(
                    *column,
                    "bad_argument" | "absent_subject" | "unreadable_backing"
                ),
                "`{}` claims to drive `{column}`, which is not a column",
                row.method
            );
            let answer = match *column {
                "bad_argument" => row.bad_argument,
                "absent_subject" => row.absent_subject,
                _ => row.unreadable_backing,
            };
            assert_ne!(
                answer, NotApplicable,
                "`{}` claims a test drives `{column}` and the table says the \
                 condition does not arise there",
                row.method
            );
            driven += 1;
        }
    }

    let total = TABLE.len() * 3;
    let applicable = TABLE
        .iter()
        .flat_map(|row| [row.bad_argument, row.absent_subject, row.unreadable_backing])
        .filter(|answer| *answer != NotApplicable)
        .count();

    let undriven = applicable - driven;
    assert!(
        undriven <= UNDRIVEN_CEILING,
        "{undriven} of {applicable} applicable cells are nobody's measurement, \
         above the ceiling of {UNDRIVEN_CEILING}. A cell nobody drives is one \
         reader's account of the source. Drive the new one, or lower the ceiling \
         deliberately when you drive more; adding a method without driving it is \
         what this counts. ({driven} driven, {total} cells in all.)"
    );
}

#[test]
fn a_history_read_cut_at_its_limit_says_how_many_reports_there_are() {
    let (fixture, daemon, mut client) = rig("historycut");
    let dir = fixture.project().join(".resolute");
    std::fs::create_dir_all(&dir).expect("the project directory is ours to make");
    std::fs::write(
        dir.join("project.toml"),
        "[project]\nname = \"ledger\"\nsummary = \"A ledger to keep\"\n\n\
         [[role]]\nagent = \"bookkeeper\"\nrole = \"Bookkeeper\"\n\n\
         [[metric]]\nname = \"ledger_lines\"\nreporter = \"bookkeeper\"\n\
         type = \"number\"\nsummary = \"the ledger lines\"\n",
    )
    .expect("the project file is ours to write");
    let lines: String = (0..60u64)
        .map(|seq| {
            resolute::reporting::history::HistoryEntry {
                metric: "ledger_lines".into(),
                value: json!(seq),
                reporter: "bookkeeper".into(),
                project: "ledger".into(),
                session: "s_ledger".into(),
                seq,
                ts: resolute::events::clock::iso8601(1_000_000_000 + seq as i64 * 60),
                task_id: None,
            }
            .to_line()
                + "\n"
        })
        .collect();
    std::fs::write(dir.join(resolute::reporting::history::HISTORY_FILE), lines).expect("the history is ours to write");

    let root = fixture.project().to_str().unwrap().to_string();
    let frame = client.call("scoreboard.history", json!({"project_path": root, "metric": "ledger_lines"}));
    drop(daemon);
    assert_eq!(frame["result"]["history"].as_array().map(Vec::len), Some(50), "the control failed: the read did not stop at its default limit: {frame}");
    assert_eq!(frame["result"]["total"], 60, "a history read cut at 50 of 60 reports does not say there are 60: {frame}");
}

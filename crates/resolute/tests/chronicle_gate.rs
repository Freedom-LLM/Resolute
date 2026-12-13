#[path = "common/terminal.rs"]
mod operator_terminal;

mod common;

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
            "resolute-chronicle-{tag}-{}-{}",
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
        let project = self.root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let layout = resolute::storage::Layout::at(self.home());
        resolute::session::Meta {
            session_id: id.into(), state: resolute::session::State::Completed,
            project_path: project.canonicalize().unwrap().display().to_string(), model_id: "fixture".into(),
            parent_session: None, last_seq: 0, log_version: resolute::session::SESSION_LOG_VERSION,
            min_reader: resolute::session::SESSION_LOG_VERSION,
        }.write(&layout, resolute::storage::perms::Policy::default()).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        common::stop_fixture_daemon(&self.home());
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
        "ts": resolute::events::clock::iso8601(1_000_000_000 + seq.min(59) as i64 * 60),
        "session": "s_chron1234",
        "type": kind,
        "payload": payload,
    })
}

fn a_run() -> Vec<Value> {
    vec![
        event(
            0,
            "session_start",
            json!({"project_path": "/w", "model_id": "m", "config_snapshot": {}, "pid": 1}),
        ),
        event(
            1,
            "user_msg",
            json!({"content": "do it", "storage": "inline"}),
        ),
        event(
            2,
            "model_turn",
            json!({"turn": 1, "finish_reason": "tool_calls", "tokens_in": 100, "tokens_out": 20,
                   "latency_ms": 900, "storage": "inline"}),
        ),
        event(
            3,
            "perm_request",
            json!({"tool": "Bash", "call_id": "c1", "action_class": "write",
                   "classifier_layer": "1", "args_summary": "rm -rf build"}),
        ),
        event(
            4,
            "perm_grant",
            json!({"call_id": "c1", "decision": "granted", "operator": "operator"}),
        ),
        event(
            5,
            "tool_call",
            json!({"tool": "Bash", "call_id": "c1", "args": {}, "budget_remaining": 9}),
        ),
        event(
            6,
            "tool_result",
            json!({"call_id": "c1", "tool": "Bash", "success": true, "result": "",
                   "duration_ms": 40, "storage": "spilled", "blob_hash": "abc",
                   "stubbed_at_ingestion": true, "ingestion_threshold_bytes": 4096}),
        ),
        event(
            7,
            "context_pruned",
            json!({"pruned_spans": [{"seq": 2, "tool": "Read", "bytes": 800},
                                    {"seq": 4, "tool": "Grep", "bytes": 90}],
                   "tokens_freed": 900}),
        ),
        event(
            8,
            "subagent_spawn",
            json!({"child_session": "s_child1234", "parent_session": "s_chron1234",
                   "goal": "look", "spawn_source": "agent"}),
        ),
        event(
            9,
            "model_turn",
            json!({"turn": 2, "finish_reason": "stop", "tokens_in": 140, "tokens_out": 30,
                   "latency_ms": 1100, "storage": "inline"}),
        ),
        event(
            10,
            "session_end",
            json!({"final_state": "completed", "total_turns": 1, "total_tool_calls": 1,
                   "total_events": 11, "duration_sec": 540}),
        ),
    ]
}

fn chronicle(client: &mut Client, id: &str) -> Value {
    let frame = client.call("chronicle.run", json!({"session_id": id}));
    assert!(
        frame.get("error").is_none(),
        "chronicle.run was refused: {frame}"
    );
    frame["result"].clone()
}

fn rig(tag: &str, lines: &[Value]) -> (Fixture, Owned, Client) {
    let fixture = Fixture::new(tag);
    fixture.plant("s_chron1234", lines);
    let daemon = fixture.start_daemon();
    let token = fixture.token();
    let mut client = Client::connect_paced(&fixture.mcp_socket());
    let hello = client.call(
        "initialize",
        json!({"token": token, "clientInfo": {"name": "chronicle-gate"}}),
    );
    assert_eq!(
        hello["result"]["trust"], "operator",
        "the gate needs operator trust: {hello}"
    );
    (fixture, daemon, client)
}

#[test]
fn a_run_comes_back_as_turns_with_what_each_cost_and_what_was_withheld() {
    let (_fixture, daemon, mut client) = rig("assembled", &a_run());
    let run = chronicle(&mut client, "s_chron1234");

    assert_eq!(run["session"], "s_chron1234");
    let turns = run["turns"].as_array().expect("a list of turns");
    assert_eq!(turns.len(), 1, "{run}");
    let turn = &turns[0];
    assert_eq!(turn["opener"], "prompt");
    assert_eq!(turn["prompt"], "do it");
    assert_eq!(turn["opened_seq"], 1);
    assert_eq!(turn["closed_seq"], 9);
    assert_eq!(turn["running"], false);
    assert_eq!(turn["elapsed_secs"], 8 * 60);

    assert_eq!(turn["tokens_in"]["value"], 240);
    assert_eq!(turn["tokens_in"]["provenance"], "reported");
    assert_eq!(turn["tokens_out"]["value"], 50);
    assert_eq!(turn["latency_ms"], 2000);
    assert_eq!(turn["cost"], Value::Null);

    let tools = turn["tools"].as_array().expect("a list of tools");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["tool"], "Bash");
    assert_eq!(tools[0]["success"], true);
    assert_eq!(tools[0]["duration_ms"], 40);
    assert_eq!(tools[0]["spilled"], true);
    assert_eq!(tools[0]["stubbed_at_ingestion"], true);

    let withheld = turn["withheld"].as_array().expect("a list");
    let kinds: Vec<&str> = withheld
        .iter()
        .filter_map(|held| held["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"pruned"), "{withheld:?}");
    let pruned = withheld
        .iter()
        .find(|held| held["kind"] == "pruned")
        .expect("the pruning");
    assert_eq!(pruned["tokens"]["value"], 900);
    assert_eq!(
        pruned["spans"],
        json!([{"seq": 2, "tool": "Read", "bytes": 800},
               {"seq": 4, "tool": "Grep", "bytes": 90}]),
        "the pruned spans reached the view in a shape the runtime does not write"
    );

    assert_eq!(run["children"], json!(["s_child1234"]));
    daemon.stop();
}

#[test]
fn a_run_whose_log_has_a_hole_says_it_cannot_account_for_it() {
    let mut lines = a_run();
    lines.remove(5);
    let (_fixture, daemon, mut client) = rig("gap", &lines);
    let run = chronicle(&mut client, "s_chron1234");

    assert_eq!(run["accounted_for"], false, "{run}");
    let gaps = run["gaps"].as_array().expect("a list of gaps");
    assert_eq!(gaps.len(), 1, "{run}");
    assert_eq!(gaps[0]["after_seq"], 4);
    assert_eq!(gaps[0]["before_seq"], 6);
    assert_eq!(gaps[0]["missing"], 1);
    assert!(
        run["unaccounted"]
            .as_str()
            .is_some_and(|said| said.contains("between 4 and 6")),
        "{run}"
    );
    daemon.stop();
}

#[test]
fn a_run_shorter_than_the_session_declared_says_so() {
    let mut lines = a_run();
    lines.remove(9);
    let (_fixture, daemon, mut client) = rig("short", &lines);
    let run = chronicle(&mut client, "s_chron1234");

    assert_eq!(run["accounted_for"], false, "{run}");
    assert_eq!(run["declared_events"], 11);
    assert_eq!(run["counted_events"], 10);
    assert!(
        run["unaccounted"]
            .as_str()
            .is_some_and(|said| said.contains("11")),
        "{run}"
    );
    daemon.stop();
}

#[test]
fn an_intact_run_accounts_for_itself_and_says_nothing_is_missing() {
    let (_fixture, daemon, mut client) = rig("intact", &a_run());
    let run = chronicle(&mut client, "s_chron1234");
    assert_eq!(run["accounted_for"], true, "{run}");
    assert_eq!(run["unaccounted"], "");
    assert_eq!(run["gaps"], json!([]));
    daemon.stop();
}

#[test]
fn a_turn_still_running_reports_no_numbers_it_does_not_have() {
    let mut lines = a_run();
    lines.truncate(6);
    let (_fixture, daemon, mut client) = rig("running", &lines);
    let run = chronicle(&mut client, "s_chron1234");
    let turn = &run["turns"][0];
    assert_eq!(turn["running"], true, "{run}");
    assert_eq!(turn["closed_at"], Value::Null);
    assert_eq!(turn["elapsed_secs"], Value::Null);
    assert_eq!(turn["tools"][0]["unfinished"], true);
    daemon.stop();
}

#[test]
fn a_model_turn_that_asked_for_tools_leaves_the_turn_open() {
    let mut lines = a_run();
    lines.truncate(3);
    let (_fixture, daemon, mut client) = rig("asked-for-tools", &lines);
    let run = chronicle(&mut client, "s_chron1234");
    let turn = &run["turns"][0];
    assert_eq!(
        turn["running"], true,
        "a turn closed on a model turn that asked for a tool: {run}"
    );
    assert_eq!(turn["finish_reason"], "tool_calls");
    assert_eq!(turn["closed_seq"], Value::Null);
    daemon.stop();
}

#[test]
fn an_unattended_run_opens_on_its_trigger() {
    let lines = vec![
        event(
            0,
            "session_start",
            json!({"project_path": "/w", "model_id": "m", "config_snapshot": {}, "pid": 1,
                   "wake_reason": "cron_fired", "agent": "minuteman"}),
        ),
        event(
            1,
            "model_turn",
            json!({"turn": 1, "finish_reason": "stop", "tokens_in": 10, "tokens_out": 2,
                   "latency_ms": 5, "storage": "inline"}),
        ),
    ];
    let (_fixture, daemon, mut client) = rig("unattended", &lines);
    let run = chronicle(&mut client, "s_chron1234");
    let turn = &run["turns"][0];
    assert_eq!(turn["opener"], "wake", "{run}");
    assert_eq!(turn["wake_reason"], "cron_fired");
    assert_eq!(turn["agent"], "minuteman");
    assert_eq!(turn["prompt"], Value::Null);
    daemon.stop();
}

#[test]
fn a_run_carries_the_chains_verdict_rather_than_a_second_opinion() {
    let (fixture, daemon, mut client) = rig("chain", &a_run());
    let run = chronicle(&mut client, "s_chron1234");
    assert!(
        run["chain"]
            .as_str()
            .is_some_and(|said| said.contains("no chain file")),
        "a planted log has no chain and the run did not say so: {run}"
    );

    let dir = fixture.home().join("sessions").join("s_chron1234");
    let log = dir.join("events.jsonl");
    let lines: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    std::fs::remove_file(&log).unwrap();
    let policy = resolute::storage::perms::Policy::default();
    let mut chain = resolute::events::chain::Chain::beside(&log);
    for (index, line) in lines.iter().enumerate() {
        resolute::storage::atomic::append_line(&log, line, policy).unwrap();
        chain.extend(&log, index as u64, line, policy).unwrap();
    }
    let chained = chronicle(&mut client, "s_chron1234");
    assert!(
        chained["chain"]
            .as_str()
            .is_some_and(|said| said.contains("match the chain")),
        "a chained log did not carry its intact verdict: {chained}"
    );

    let body = std::fs::read_to_string(&log).unwrap();
    std::fs::write(
        &log,
        body.replacen("\"seq\":2", "\"seq\":2,\"quiet\":true", 1),
    )
    .unwrap();
    let broken = chronicle(&mut client, "s_chron1234");
    assert!(
        broken["chain"]
            .as_str()
            .is_some_and(|said| said.contains("does not match the chain")),
        "an edited log did not carry the chain's refusal: {broken}"
    );
    daemon.stop();
}

#[test]
fn a_monitor_token_is_refused_because_chronicle_carries_prompts_in_full() {
    let fixture = Fixture::new("trust");
    fixture.plant("s_chron1234", &a_run());
    let daemon = fixture.start_daemon();
    let (text, ok) = fixture.cli_at_terminal(&["mcp", "server", "token", "generate", "--trust", "monitor"]);
    assert!(ok, "{text}");
    let token = text
        .lines()
        .map(str::trim)
        .find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit()))
        .unwrap_or_else(|| panic!("no token in: {text:?}"))
        .to_string();

    let mut client = Client::connect_paced(&fixture.mcp_socket());
    let hello = client.call(
        "initialize",
        json!({"token": token, "clientInfo": {"name": "monitor"}}),
    );
    assert_eq!(hello["result"]["trust"], "monitor", "{hello}");
    let frame = client.call("chronicle.run", json!({"session_id": "s_chron1234"}));
    assert!(
        frame.get("error").is_some(),
        "a monitor token read a run in full: {frame}"
    );
    assert!(
        frame["error"]["message"]
            .as_str()
            .is_some_and(|said| said.contains("monitor") && said.contains("chronicle.run")),
        "{frame}"
    );

    let tools = client.call("tools/list", json!({}));
    let advertised: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|tool| tool["name"].as_str())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        !advertised.contains(&"chronicle.run"),
        "a monitor token is offered a method it cannot call: {advertised:?}"
    );
    assert!(
        !advertised.contains(&"chronicle.why"),
        "a monitor token is offered a method it cannot call: {advertised:?}"
    );
    assert!(
        !advertised.contains(&"chronicle.export"),
        "a monitor token is offered a method it cannot call: {advertised:?}"
    );

    let exported_to = fixture.root.join("monitor-should-not-write.json");
    let refused = client.call(
        "chronicle.export",
        json!({"session_id": "s_chron1234", "to": exported_to.display().to_string()}),
    );
    assert!(
        refused.get("error").is_some(),
        "a monitor token wrote a session's prompts to a file it named: {refused}"
    );
    assert_eq!(
        refused["error"]["code"], -32003,
        "the export was refused, but for some reason other than the trust of the \
         token that asked, so this arm would pass with the trust check removed: \
         {refused}"
    );
    assert!(
        !exported_to.exists(),
        "a refused export still put the session on disk"
    );

    let explained = client.call(
        "chronicle.why",
        json!({"session_id": "s_chron1234", "seq": 3}),
    );
    assert!(
        explained.get("error").is_some(),
        "a monitor token read an explanation carrying the call as it was written: {explained}"
    );
    daemon.stop();
}

#[test]
fn a_run_can_be_asked_for_in_parts_and_says_when_it_stopped_short() {
    let (_fixture, daemon, mut client) = rig("windowed", &a_run());
    let frame = client.call(
        "chronicle.run",
        json!({"session_id": "s_chron1234", "limit": 3}),
    );
    let run = frame["result"].clone();
    assert_eq!(run["truncated"], true, "{run}");
    assert_eq!(run["counted_events"], 3);

    let later = client.call(
        "chronicle.run",
        json!({"session_id": "s_chron1234", "from_seq": 9}),
    );
    let tail = later["result"].clone();
    assert_eq!(tail["from_seq"], 9, "{tail}");
    assert_eq!(tail["counted_events"], 2);
    assert_eq!(tail["truncated"], false);
    assert_eq!(tail["partial"], true);
    assert_eq!(
        tail["accounted_for"], true,
        "an honest windowed read was called unaccountable: {tail}"
    );
    assert_eq!(tail["unaccounted"], "");
    daemon.stop();
}

#[test]
fn a_line_the_reader_cannot_parse_is_counted_rather_than_skipped_silently() {
    let fixture = Fixture::new("unreadable");
    fixture.plant("s_chron1234", &a_run());
    let log = fixture
        .home()
        .join("sessions")
        .join("s_chron1234")
        .join("events.jsonl");
    let body = std::fs::read_to_string(&log).unwrap();
    std::fs::write(&log, format!("{body}not an event\n")).unwrap();

    let daemon = fixture.start_daemon();
    let token = fixture.token();
    let mut client = Client::connect_paced(&fixture.mcp_socket());
    client.call(
        "initialize",
        json!({"token": token, "clientInfo": {"name": "chronicle-gate"}}),
    );
    let run = chronicle(&mut client, "s_chron1234");
    assert_eq!(run["unreadable_lines"], 1, "{run}");
    daemon.stop();
}

#[test]
fn a_session_with_no_log_is_refused_rather_than_answered_with_an_empty_run() {
    let (_fixture, daemon, mut client) = rig("missing", &a_run());
    let frame = client.call("chronicle.run", json!({"session_id": "s_nothere1234"}));
    assert!(frame.get("error").is_some(), "{frame}");
    assert!(
        frame["error"]["message"]
            .as_str()
            .is_some_and(|said| said.contains("s_nothere1234")),
        "{frame}"
    );
    daemon.stop();
}

#[test]
fn an_element_is_explained_from_the_log_with_the_rule_that_governs_it() {
    let (_fixture, daemon, mut client) = rig("why", &a_run());
    let frame = client.call(
        "chronicle.why",
        json!({"session_id": "s_chron1234", "seq": 3}),
    );
    assert!(frame.get("error").is_none(), "{frame}");
    let why = &frame["result"];
    assert_eq!(why["seq"], 3);
    assert_eq!(why["type"], "perm_request");
    assert!(
        why["subject"].as_str().is_some_and(|s| s.contains("Bash")),
        "{why}"
    );
    let because = why["because"]
        .as_array()
        .expect("a causal chain")
        .iter()
        .filter_map(|line| line.as_str())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(because.contains("write"), "{because}");
    assert!(because.contains("rm -rf build"), "{because}");
    assert!(because.contains("granted"), "{because}");
    assert_eq!(why["points_at"], json!([4]));
    assert!(
        why["rule"].as_str().is_some_and(|rule| !rule.is_empty()),
        "{why}"
    );
    daemon.stop();
}

#[test]
fn pruning_is_explained_with_the_spans_the_deltas_and_the_rule() {
    let (_fixture, daemon, mut client) = rig("why-prune", &a_run());
    let frame = client.call(
        "chronicle.why",
        json!({"session_id": "s_chron1234", "seq": 7}),
    );
    let why = &frame["result"];
    assert_eq!(why["type"], "context_pruned");
    assert_eq!(why["points_at"], json!([2, 4]));
    let rule = why["rule"].as_str().expect("a rule");
    assert!(rule.contains("threshold"), "{rule}");
    assert!(rule.contains("Pinning"), "{rule}");
    daemon.stop();
}

#[test]
fn an_event_recording_what_the_model_produced_is_refused_rather_than_narrated() {
    let (_fixture, daemon, mut client) = rig("why-model", &a_run());
    let frame = client.call(
        "chronicle.why",
        json!({"session_id": "s_chron1234", "seq": 2}),
    );
    assert!(frame.get("error").is_some(), "{frame}");
    assert!(
        frame["error"]["message"]
            .as_str()
            .is_some_and(|said| said.contains("runtime's decisions only")),
        "{frame}"
    );
    daemon.stop();
}

#[test]
fn a_log_that_could_not_be_read_in_full_does_not_claim_the_event_is_absent() {
    let fixture = Fixture::new("why-unreadable");
    fixture.plant("s_chron1234", &a_run());
    let log = fixture
        .home()
        .join("sessions")
        .join("s_chron1234")
        .join("events.jsonl");
    let body = std::fs::read_to_string(&log).unwrap();
    std::fs::write(&log, format!("{body}not an event\n")).unwrap();

    let daemon = fixture.start_daemon();
    let token = fixture.token();
    let mut client = Client::connect_paced(&fixture.mcp_socket());
    client.call(
        "initialize",
        json!({"token": token, "clientInfo": {"name": "why-unreadable"}}),
    );
    let frame = client.call(
        "chronicle.why",
        json!({"session_id": "s_chron1234", "seq": 4040}),
    );
    let said = frame["error"]["message"].as_str().unwrap_or_default();
    assert!(
        said.contains("could be read") && said.contains("1 line"),
        "a log the reader could not finish was reported as one that holds no such \
         event: {said}"
    );
    daemon.stop();
}

#[test]
fn an_explanation_of_an_event_that_is_not_there_names_the_number_asked_for() {
    let (_fixture, daemon, mut client) = rig("why-absent", &a_run());
    let frame = client.call(
        "chronicle.why",
        json!({"session_id": "s_chron1234", "seq": 4040}),
    );
    assert!(frame.get("error").is_some(), "{frame}");
    assert!(
        frame["error"]["message"]
            .as_str()
            .is_some_and(|said| said.contains("4040")),
        "{frame}"
    );

    let no_seq = client.call("chronicle.why", json!({"session_id": "s_chron1234"}));
    assert!(no_seq.get("error").is_some(), "{no_seq}");
    daemon.stop();
}

#[test]
fn a_refused_permission_is_never_offered_a_way_to_grant_itself() {
    let mut lines = a_run();
    lines[4] = event(
        4,
        "perm_grant",
        json!({"call_id": "c1", "decision": "denied", "operator": "operator"}),
    );
    let (_fixture, daemon, mut client) = rig("why-deny", &lines);
    for seq in [3, 4] {
        let frame = client.call(
            "chronicle.why",
            json!({"session_id": "s_chron1234", "seq": seq}),
        );
        let whole = frame["result"].to_string().to_lowercase();
        for offer in ["grant it now", "allow this", "click", "press", "retry with"] {
            assert!(
                !whole.contains(offer),
                "a refusal offered a way out of itself: {whole}"
            );
        }
    }
    daemon.stop();
}

#[test]
fn a_run_is_written_to_a_file_that_reads_on_its_own() {
    let (fixture, daemon, mut client) = rig("export", &a_run());
    let out = fixture.root.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let to = out.join("run.json");
    let frame = client.call(
        "chronicle.export",
        json!({"session_id": "s_chron1234", "to": to.display().to_string()}),
    );
    assert!(frame.get("error").is_none(), "{frame}");
    assert_eq!(frame["result"]["events"], 11);
    assert_eq!(frame["result"]["chain_state"], "unestablished");
    assert_eq!(
        frame["result"]["chain_covers_whole_log"],
        serde_json::Value::Null,
        "the frame answered a coverage question the runtime never established, while \
         the sentence in the same frame says nothing can be said: {frame}"
    );
    assert_eq!(
        frame["result"]["chain_unchained_lines_before"],
        serde_json::Value::Null
    );
    assert!(to.exists(), "the export named a path it did not write");

    let document: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&to).unwrap()).unwrap();
    assert_eq!(document["format"], "resolute-chronicle-export");
    assert_eq!(document["events"].as_array().unwrap().len(), 11);
    assert_eq!(document["run"]["turns"].as_array().unwrap().len(), 1);
    assert_eq!(document["events"][1]["payload"]["content"], "do it");
    assert_eq!(
        document["meta"]["chain"]["state"], "unestablished",
        "a session with no chain was reported to a machine reader as one whose chain \
         FAILED, which is a finding the runtime never made"
    );
    assert_eq!(frame["result"]["chain_state"], "unestablished");
    assert!(
        frame["result"]["says"]
            .as_str()
            .is_some_and(|said| said.contains("carries no chain")),
        "{frame}"
    );

    let again = client.call(
        "chronicle.export",
        json!({"session_id": "s_chron1234", "to": to.display().to_string()}),
    );
    assert!(
        again.get("error").is_some(),
        "an export wrote over a record already there: {again}"
    );
    daemon.stop();
}

#[test]
fn an_export_refuses_a_path_that_is_not_the_operators_to_name() {
    let (_fixture, daemon, mut client) = rig("export-path", &a_run());
    let frame = client.call(
        "chronicle.export",
        json!({"session_id": "s_chron1234", "to": "run.json"}),
    );
    assert!(frame.get("error").is_some(), "{frame}");
    assert!(
        frame["error"]["message"]
            .as_str()
            .is_some_and(|said| said.contains("absolute path")),
        "{frame}"
    );
    daemon.stop();
}

#[test]
fn an_export_is_refused_a_path_that_walks_out_of_the_one_it_was_given() {
    let (fixture, daemon, mut client) = rig("export-dots", &a_run());
    let out = fixture.root.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let escaped = out.join("..").join("run.json");
    let frame = client.call(
        "chronicle.export",
        json!({"session_id": "s_chron1234", "to": escaped.display().to_string()}),
    );
    assert!(frame.get("error").is_some(), "{frame}");
    assert!(
        frame["error"]["message"]
            .as_str()
            .is_some_and(|said| said.contains("holds the segment `..`")),
        "the refusal did not name the segment it refused, so it may have refused for \
         another reason entirely: {frame}"
    );
    assert!(
        !fixture.root.join("run.json").exists(),
        "the export walked out of the directory it was given"
    );

    let absent = fixture.root.join("nowhere");
    let frame = client.call(
        "chronicle.export",
        json!({"session_id": "s_chron1234",
               "to": absent.join("run.json").display().to_string()}),
    );
    assert!(frame.get("error").is_some(), "{frame}");
    assert!(
        frame["error"]["message"]
            .as_str()
            .is_some_and(|said| said.contains("names a directory that is not there")),
        "the refusal did not name the absent directory, so it may have refused for \
         another reason entirely: {frame}"
    );
    assert!(
        !absent.exists(),
        "a refused export created the directory it refused to write into"
    );
    daemon.stop();
}

#[test]
fn the_method_is_declared_so_it_is_discoverable_and_routed() {
    let declared = resolute::mcp::provider::METHODS
        .iter()
        .find(|method| method.name == "chronicle.run")
        .expect("chronicle.run is not in the method table");
    assert_eq!(declared.required, &["session_id"]);
    let why = resolute::mcp::provider::METHODS
        .iter()
        .find(|method| method.name == "chronicle.why")
        .expect("chronicle.why is not in the method table");
    assert_eq!(why.required, &["session_id", "seq"]);
    let export = resolute::mcp::provider::METHODS
        .iter()
        .find(|method| method.name == "chronicle.export")
        .expect("chronicle.export is not in the method table");
    assert_eq!(export.required, &["session_id", "to"]);
    assert!(resolute::mcp::provider::category_of("chronicle.export").is_some());
    assert!(
        resolute::mcp::provider::category_of("chronicle.why").is_some(),
        "chronicle.why has no category, so it routes to nothing"
    );
    assert!(
        resolute::mcp::provider::category_of("chronicle.run").is_some(),
        "chronicle.run has no category, so it routes to nothing"
    );
    assert!(
        resolute::mcp::provider::category_of("chronicle.invented").is_none(),
        "an undeclared chronicle method routes"
    );
}

fn front_end(named: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("the crate sits two directories below the repository root")
        .join("dashboard/src")
        .join(named);
    std::fs::read_to_string(&path).unwrap_or_else(|why| panic!("dashboard/src/{named}: {why}"))
}

fn the_full_page() -> String {
    front_end("components/ChroniclePage.tsx")
}

fn steps_of(tag: &str, lines: &[Value]) -> (Fixture, Value) {
    let fixture = Fixture::new(tag);
    fixture.plant("s_chron1234", lines);
    let layout = resolute::storage::Layout::at(fixture.home());
    let read = resolute::chronicle::steps::steps(&layout, "s_chron1234", 0, 2000, false)
        .unwrap_or_else(|why| panic!("the steps of a planted run could not be read: {why:?}"));
    (fixture, read)
}

fn page_sources(dir: &std::path::Path, found: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|why| panic!("{}: {why}", dir.display())) {
        let path = entry.unwrap_or_else(|why| panic!("an entry of {} could not be read: {why}", dir.display())).path();
        if path.is_dir() {
            page_sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "ts" || ext == "tsx") {
            found.push((path.display().to_string(), std::fs::read_to_string(&path).unwrap_or_else(|why| panic!("{}: {why}", path.display()))));
        }
    }
}

#[test]
fn the_left_menu_opens_the_page_that_reads_steps_and_no_page_reads_a_run() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("the crate sits two directories below the repository root")
        .join("dashboard/src");
    let mut sources = Vec::new();
    page_sources(&root, &mut sources);
    assert!(
        sources.iter().any(|(path, _)| path.ends_with("components/ChroniclePage.tsx")),
        "the control failed: the walk of dashboard/src did not find the full Chronicle page"
    );
    let reading_a_run: Vec<&String> = sources.iter().filter(|(_, text)| text.contains("'chronicle.run'")).map(|(path, _)| path).collect();
    assert!(
        reading_a_run.is_empty(),
        "a page reads the turn-by-turn run, which the left menu does not open: {reading_a_run:?}"
    );
    assert!(
        the_full_page().contains("type: 'chronicle.steps'"),
        "the full Chronicle page does not read the session as steps"
    );
    assert!(
        front_end("App.tsx").contains("<ChroniclePage key={chronicleFor} session={chronicleFor}"),
        "the left menu Chronicle does not open the full Chronicle page for the session it names. \
         The menu's Chronicle in dashboard/src/App.tsx is the one to change"
    );
}

#[test]
fn the_full_page_reads_each_field_of_a_step_as_the_shape_the_daemon_writes() {
    let (_fixture, read) = steps_of("step-shapes", &a_run());
    let steps = read["steps"].as_array().expect("the steps of a run");
    assert!(steps.len() > 1, "the control failed: the planted run folded into no steps: {read}");
    let source = the_full_page();
    let expected: &[(&str, &str, &str)] = &[
        ("seq", "number", "num(row.seq)"),
        ("seqs", "list", "Array.isArray(row.seqs)"),
        ("kind", "string", "String(row.kind)"),
        ("summary", "string", "String(row.summary"),
        ("ts", "string", "String(row.ts"),
        ("ended_ts", "maybe-string", "typeof row.ended_ts === 'string'"),
        ("duration_ms", "maybe-number", "num(row.duration_ms)"),
        ("tokens_in", "maybe-number", "num(row.tokens_in)"),
        ("tokens_out", "maybe-number", "num(row.tokens_out)"),
        ("cost", "maybe-number", "num(row.cost)"),
        ("status", "string", "String(row.status"),
        ("turn", "maybe-number", "num(row.turn)"),
        ("tool", "maybe-string", "typeof row.tool === 'string'"),
        ("native_tool", "maybe-boolean", "typeof row.native_tool === 'boolean'"),
        ("call_id", "maybe-string", "typeof row.call_id === 'string'"),
    ];
    for (field, shape, read_as) in expected {
        for step in steps {
            let held = &step[*field];
            let actual = match held {
                Value::Number(_) => "number",
                Value::Bool(_) => "boolean",
                Value::String(_) => "string",
                Value::Array(_) => "list",
                Value::Null => "null",
                other => panic!("`{field}` came back as {other}, which is none of the shapes"),
            };
            let agrees = actual == *shape || shape.strip_prefix("maybe-").is_some_and(|inner| actual == inner || actual == "null");
            assert!(
                agrees,
                "the daemon writes `{field}` of a step as a {actual} and this walk holds the page to a {shape}, so the walk itself is out of date: {step}"
            );
        }
        assert!(
            source.contains(read_as),
            "the daemon writes `{field}` of a step as a {shape} and the full Chronicle page does not read it as one (`{read_as}`)"
        );
        let field_at = regex::escape(field);
        let readings = [
            format!(r"\bnum\(row\.{field_at}\)"),
            format!(r"\bNumber\(row\.{field_at}\b"),
            format!(r"\bString\(row\.{field_at}\b"),
            format!(r"\brow\.{field_at} === true"),
            format!(r"typeof row\.{field_at} === 'string'"),
            format!(r"typeof row\.{field_at} === 'boolean'"),
            format!(r"Array\.isArray\(row\.{field_at}\)"),
        ];
        let used: Vec<&String> = readings
            .iter()
            .filter(|reading| regex::Regex::new(reading).unwrap().is_match(&source))
            .collect();
        assert_eq!(
            used.len(),
            1,
            "the full Chronicle page reads `{field}` of a step in more than one way ({used:?}), so two readings of one field can disagree"
        );
    }
}

#[test]
fn the_sentence_the_daemon_writes_about_a_logs_chain_reaches_the_full_page() {
    let (_fixture, read) = steps_of("said", &a_run());
    let said = read["chain"].as_str().unwrap_or_default();
    assert!(!said.is_empty(), "the steps of a log come back with nothing said about its chain: {read}");
    let whole = regex::Regex::new(r"^(The one event in this log matches the chain\.|All \d+ events match the chain\.|Imported history explicitly accepted by the owner)").unwrap();
    assert!(
        !whole.is_match(said),
        "the control failed: a planted log with no chain file is said to be whole: {said}"
    );
    let source = the_full_page();
    assert!(
        source.contains(&format!("const WHOLE_CHAIN = /{}/", whole.as_str())),
        "the full Chronicle page decides a chain is whole by other words than this gate, so a sentence about a broken log can be drawn as a quiet hint"
    );
    assert!(
        source.contains("!chainHolds(chain)") && source.contains("{chain}"),
        "the daemon says what is wrong with a log's chain and the full Chronicle page renders it nowhere, so an operator reading a broken log is not told"
    );
}

#[test]
fn a_log_is_read_without_attaching_to_the_session_that_wrote_it() {
    let (_fixture, daemon, mut client) = rig("detached", &a_run());
    let run = chronicle(&mut client, "s_chron1234");
    daemon.stop();
    assert!(
        run["turns"].as_array().is_some_and(|held| !held.is_empty()),
        "a session nobody attached to gives up no turns, so a finished run can only \
         be read by starting it again: {run}"
    );

    let rail = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("the crate sits two directories below the repository root")
        .join("dashboard/src/components/Rail.tsx");
    let source =
        std::fs::read_to_string(&rail).unwrap_or_else(|why| panic!("{}: {why}", rail.display()));
    assert!(
        source.contains("onViewLog={onViewLog}"),
        "the rail does something of its own between an operator asking for a log and \
         the page reading it, and the only thing there is to do is attach — which a \
         session the daemon is not running refuses, so the log on disk is never shown"
    );
}

fn child_log(home: &std::path::Path) -> (String, Vec<String>) {
    for entry in common::reads::absent_or_list(&home.join("sessions")) {
        let log = entry.path().join("events.jsonl");
        let text = common::reads::absent_or_read(&log);
        if text.is_empty() {
            continue;
        }
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        let first: Value = serde_json::from_str(&lines[0]).unwrap();
        if first["type"] == "session_start" && first["payload"]["parent_session"].is_string() {
            return (entry.file_name().to_string_lossy().to_string(), lines);
        }
    }
    panic!("no child session was written under {}", home.display());
}

fn turns_of(home: &std::path::Path, session: &str) -> Vec<Value> {
    let layout = resolute::storage::Layout::at(home);
    let run = resolute::chronicle::read::run(&layout, session, 0, 10_000)
        .unwrap_or_else(|refusal| panic!("the child's run was refused: {}", refusal.told()));
    run["turns"].as_array().cloned().unwrap_or_default()
}

#[test]
fn a_spawned_child_runs_one_turn_that_closes_when_the_child_is_done() {
    let fixture = common::Fixture::new("chronicle-child");
    let provider = common::FakeProvider::start(vec![
        common::Reply::tool("Spawn", "{\"goal\":\"read the build log\"}"),
        common::Reply::text("REPORT: the log is clean."),
        common::Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n",
        provider.base_url()
    ));
    let screen = fixture.cli(&["run", "get a second opinion"]).all();
    let (child, lines) = child_log(&fixture.home());
    let kinds: Vec<String> = lines
        .iter()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["type"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(
        kinds.contains(&"session_end".to_string()) && kinds.contains(&"user_msg".to_string()),
        "the child did not run to its end with its goal in the log: {kinds:?}\n{screen}"
    );

    let done = turns_of(&fixture.home(), &child);
    assert_eq!(
        done.len(),
        1,
        "a child that ran one goal to its end is shown as {} turns: {done:?}",
        done.len()
    );
    assert_eq!(done[0]["opener"], "spawn", "the child's turn is not the spawn that made it");
    assert_eq!(done[0]["prompt"], "read the build log", "the spawn turn does not carry its goal");
    assert_eq!(
        done[0]["running"], false,
        "a child whose log ends completed is shown with a turn still running: {done:?}"
    );

    eprintln!("the child {child} logged {kinds:?}");
    let goal_at = kinds.iter().position(|kind| kind == "user_msg").unwrap();
    let still = common::Fixture::new("chronicle-child-working");
    let dir = still.home().join("sessions").join(&child);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("events.jsonl"), lines[..=goal_at].join("\n") + "\n").unwrap();
    let working = turns_of(&still.home(), &child);
    assert_eq!(
        working.len(),
        1,
        "a child that has its goal and no answer yet is shown as {} turns: {working:?}",
        working.len()
    );
    assert_eq!(
        working[0]["running"], true,
        "a child still waiting on its model is not shown as running: {working:?}"
    );
}

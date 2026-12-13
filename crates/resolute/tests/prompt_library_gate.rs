#[path = "common/terminal.rs"]
mod operator_terminal;

#[path = "common/mcp.rs"]
mod mcp_client;
use mcp_client::Client;

#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-prompts-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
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

    fn mcp_socket(&self) -> PathBuf {
        self.home().join("mcp.sock")
    }

    fn cli(&self, args: &[&str]) -> (String, bool) {
        self.cli_with_stdin(args, std::process::Stdio::null())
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
            String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr),
            out.status.success(),
        )
    }

    fn token(&self, trust: &str) -> String {
        let mut argv = vec!["mcp", "server", "token", "generate", "--trust", trust];
        if trust == "limited" {
            argv.extend_from_slice(&["--tools", "Read,Grep,resolute/prompts"]);
        }
        let (said, ok) = self.cli_at_terminal(&argv);
        assert!(ok, "a `{trust}` token was not issued:\n{said}");
        said.lines()
            .map(str::trim)
            .find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit()))
            .unwrap_or_else(|| panic!("no token in:\n{said}"))
            .to_string()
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
        while Instant::now() < deadline && !self.mcp_socket().exists() {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            self.mcp_socket().exists(),
            "the daemon never opened the MCP socket, so no client can reach the \
             prompt library through it"
        );
        daemon
    }

    fn connect(&self, trust: &str) -> Client {
        let token = self.token(trust);
        let mut client = Client::connect_paced(&self.mcp_socket());
        let hello = client.authenticate(&token, "prompt-library-gate");
        assert!(
            hello.get("error").is_none(),
            "a `{trust}` client could not authenticate: {hello}"
        );
        client
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn result(frame: &Value) -> &Value {
    frame.get("result").unwrap_or_else(|| {
        panic!("the call did not answer with a result: {frame}");
    })
}

fn refusal(frame: &Value) -> String {
    let error = frame
        .get("error")
        .unwrap_or_else(|| panic!("the call was answered rather than refused: {frame}"));
    error["message"].as_str().unwrap_or_default().to_string()
}

fn names(listing: &Value) -> Vec<String> {
    listing["prompts"]
        .as_array()
        .unwrap_or_else(|| panic!("the listing carries no prompts array: {listing}"))
        .iter()
        .map(|prompt| prompt["name"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[test]
fn a_prompt_is_created_listed_read_changed_and_deleted_over_the_wire() {
    let fixture = Fixture::new("roundtrip");
    let daemon = fixture.start_daemon();
    let mut client = fixture.connect("operator");

    let created = client.call(
        "prompt.create",
        json!({
            "name": "release checklist",
            "category": "shipping",
            "body": "Walk the checklist and say which step you are on.",
        }),
    );
    let id = result(&created)["id"]
        .as_str()
        .unwrap_or_else(|| panic!("create answered without an id: {created}"))
        .to_string();

    let listed = client.call("prompt.list", json!({}));
    assert!(
        names(result(&listed)).contains(&"release checklist".to_string()),
        "a prompt that was just created is not in the listing: {}",
        result(&listed)
    );
    assert!(
        result(&listed)["categories"]
            .as_array()
            .is_some_and(|all| all.iter().any(|one| one == "shipping")),
        "the category the prompt was filed under is not among the categories: {}",
        result(&listed)
    );

    let read = client.call("prompt.get", json!({"id": id}));
    assert_eq!(
        result(&read)["body"],
        "Walk the checklist and say which step you are on.",
        "the body read back is not the body written: {}",
        result(&read)
    );

    let changed = client.call(
        "prompt.update",
        json!({"id": id, "updated_at": result(&read)["updated_at"], "body": "Say which step you are on before you act."}),
    );
    assert_eq!(
        result(&changed)["body"],
        "Say which step you are on before you act.",
        "the update did not take: {}",
        result(&changed)
    );
    assert_eq!(
        result(&changed)["name"],
        "release checklist",
        "an update that names only a body changed the name too: {}",
        result(&changed)
    );

    let read_again = client.call("prompt.get", json!({"id": id}));
    assert_eq!(
        result(&read_again)["body"],
        "Say which step you are on before you act.",
        "the change was answered but not stored: {}",
        result(&read_again)
    );

    let deleted = client.call("prompt.delete", json!({"id": id, "updated_at":result(&read_again)["updated_at"]}));
    assert_eq!(
        result(&deleted)["deleted"],
        id,
        "delete did not name what it deleted: {}",
        result(&deleted)
    );

    let gone = client.call("prompt.get", json!({"id": id}));
    assert!(
        !refusal(&gone).is_empty(),
        "a deleted prompt is still served: {gone}"
    );

    let after = client.call("prompt.list", json!({}));
    assert!(
        !names(result(&after)).contains(&"release checklist".to_string()),
        "a deleted prompt is still listed: {}",
        result(&after)
    );

    fixture.cli(&["daemon", "stop"]);
    daemon.stop();
}

#[test]
fn a_prompt_is_read_by_every_trust_level_and_written_by_the_operator_alone() {
    let fixture = Fixture::new("trust");
    let daemon = fixture.start_daemon();

    let mut operator = fixture.connect("operator");
    let created = operator.call(
        "prompt.create",
        json!({"name": "triage", "category": "review", "body": "Read the diff first."}),
    );
    let id = result(&created)["id"]
        .as_str()
        .expect("create answered without an id")
        .to_string();

    for trust in ["monitor", "limited"] {
        let mut client = fixture.connect(trust);

        if trust == "monitor" {
            for (method, params) in [("prompt.list", json!({})), ("prompt.get", json!({"id": id.clone()}))] {
                let answer = client.call(method, params);
                assert!(
                    !refusal(&answer).is_empty(),
                    "`{method}` from a `monitor` client was refused without a word: {answer}"
                );
            }
        } else {
            let listed = client.call("prompt.list", json!({}));
            assert!(
                names(result(&listed)).contains(&"triage".to_string()),
                "a `{trust}` client whose tools name the prompt library cannot read it: {}",
                result(&listed)
            );
            let read = client.call("prompt.get", json!({"id": id.clone()}));
            assert_eq!(
                result(&read)["body"],
                "Read the diff first.",
                "a `{trust}` client cannot read a prompt by id: {}",
                result(&read)
            );
        }

        for (method, params) in [
            (
                "prompt.create",
                json!({"name": "sneak", "category": "review", "body": "no"}),
            ),
            ("prompt.update", json!({"id": id.clone(), "body": "no"})),
            ("prompt.delete", json!({"id": id.clone()})),
        ] {
            let answer = client.call(method, params);
            let said = refusal(&answer);
            assert!(
                said.contains("operator"),
                "`{method}` from a `{trust}` client was not refused with what an \
                 operator would have to do: {answer}"
            );
        }
    }

    let still_there = operator.call("prompt.get", json!({"id": id}));
    assert_eq!(
        result(&still_there)["body"],
        "Read the diff first.",
        "a client that may not write changed the library anyway: {}",
        result(&still_there)
    );

    fixture.cli(&["daemon", "stop"]);
    daemon.stop();
}

#[test]
fn the_library_the_wire_writes_is_the_library_the_command_line_reads() {
    let fixture = Fixture::new("onestore");
    let daemon = fixture.start_daemon();
    let mut client = fixture.connect("operator");

    let created = client.call(
        "prompt.create",
        json!({
            "name": "handover",
            "category": "shipping",
            "body": "Say what is done and what is not.",
        }),
    );
    assert!(
        result(&created)["id"].is_string(),
        "the prompt this reads back for was never written: {created}"
    );

    let (said, ok) = fixture.cli(&["prompt", "list"]);
    assert!(ok, "`resolute prompt list` failed:\n{said}");
    assert!(
        said.contains("handover"),
        "a prompt written over the wire is not in what the command line lists, \
         so the two surfaces are not one library:\n{said}"
    );

    fixture.cli(&["daemon", "stop"]);
    daemon.stop();
}

fn stale_prompt_update_is_refused(through_tool: bool) {
    let fixture = Fixture::new(if through_tool { "stale-tool-update" } else { "stale-method-update" });
    let daemon = fixture.start_daemon();
    let mut first = fixture.connect("operator");
    let mut other = fixture.connect("operator");
    let created = first.call("prompt.create", json!({"name":"Held prompt", "category":"review", "body":"Original body"}));
    let id = result(&created)["id"].as_str().unwrap().to_string();
    let read = first.call("prompt.get", json!({"id":id}));
    let stamp = result(&read)["updated_at"].clone();
    let changed = other.call("prompt.update", json!({"id":id, "updated_at":stamp, "body":"Other writer's body"}));
    assert_eq!(result(&changed)["body"], "Other writer's body");
    assert!(result(&changed)["updated_at"].as_i64().unwrap() > stamp.as_i64().unwrap());
    let args = json!({"id":id, "updated_at":stamp, "body":"Stale body", "name":"Stale name"});
    let stale = if through_tool { first.call("tools/call", json!({"name":"prompt.update", "arguments":args})) } else { first.call("prompt.update", args) };
    let held = first.call("prompt.get", json!({"id":id}));
    assert_eq!(result(&held)["body"], "Other writer's body", "a stale MCP update overwrote the other writer: {held}; response: {stale}");
    assert_eq!(result(&held)["name"], "Held prompt");
    assert_eq!(result(&held)["updated_at"], result(&changed)["updated_at"]);
    let refused = refusal(&stale);
    assert!(refused.contains("changed somewhere else after it was read here") && refused.contains("Nothing was saved. Read it again"), "{stale}");
    assert_eq!(stale["error"]["code"], -32602);
    let fresh = first.call("prompt.update", json!({"id":id, "updated_at":result(&held)["updated_at"], "name":"Fresh name"}));
    assert_eq!(result(&fresh)["name"], "Fresh name");
    assert_eq!(result(&fresh)["body"], "Other writer's body", "a name-only update lost the body");
    drop(first);
    drop(other);
    drop(daemon);
}

#[test]
fn an_mcp_prompt_update_refuses_a_change_since_the_callers_read() {
    stale_prompt_update_is_refused(false);
}

#[test]
fn the_mcp_prompt_update_tool_refuses_a_change_since_the_callers_read() {
    stale_prompt_update_is_refused(true);
}

#[test]
fn an_mcp_prompt_update_requires_the_stamp_it_read() {
    let fixture = Fixture::new("required-prompt-stamp");
    let daemon = fixture.start_daemon();
    let mut client = fixture.connect("operator");
    let created = client.call("prompt.create", json!({"name":"Held prompt", "category":"review", "body":"Held body"}));
    let id = result(&created)["id"].as_str().unwrap().to_string();
    for stamp in [None, Some(Value::Null), Some(json!("1")), Some(json!(true)), Some(json!(1.5))] {
        let mut args = json!({"id":id, "body":"Unversioned body"});
        if let Some(stamp) = stamp { args["updated_at"] = stamp; }
        let update = client.call("prompt.update", args);
        let held = client.call("prompt.get", json!({"id":id}));
        assert_eq!(result(&held)["body"], "Held body", "an update without a usable read stamp wrote: {update}");
        assert!(refusal(&update).contains("updated_at") && refusal(&update).contains("prompt.get"), "{update}");
        assert_eq!(update["error"]["code"], -32602);
    }
    let listing = client.call("tools/list", json!({}));
    let update = result(&listing)["tools"].as_array().unwrap().iter().find(|tool| tool["name"] == "prompt.update").unwrap();
    assert_eq!(update["inputSchema"]["properties"]["updated_at"]["type"], "integer");
    assert!(update["inputSchema"]["required"].as_array().unwrap().iter().any(|field| field == "updated_at"));
    drop(client);
    drop(daemon);
}

#[test]
fn an_mcp_prompt_delete_refuses_a_change_since_the_callers_read() {
    let fixture = Fixture::new("stale-delete");
    let daemon = fixture.start_daemon();
    let mut client = fixture.connect("operator");
    let created = client.call("prompt.create", json!({"name":"Held prompt", "category":"review", "body":"Held body"}));
    let id = result(&created)["id"].as_str().unwrap().to_string();
    let read = client.call("prompt.get", json!({"id":id}));
    let changed = client.call("prompt.update", json!({"id":id, "updated_at":result(&read)["updated_at"], "body":"Changed body"}));
    let deleted = client.call("prompt.delete", json!({"id":id, "updated_at":result(&read)["updated_at"]}));
    let held = client.call("prompt.get", json!({"id":id}));
    assert!(held.get("result").is_some(), "a stale delete removed the changed prompt: {deleted}; {held}");
    assert_eq!(result(&held)["body"], "Changed body");
    assert_eq!(result(&held)["updated_at"], result(&changed)["updated_at"]);
    assert!(refusal(&deleted).contains("Nothing was deleted. Read it again"), "{deleted}");
    assert_eq!(deleted["error"]["code"], -32602);
    let fresh = client.call("prompt.delete", json!({"id":id, "updated_at":result(&held)["updated_at"]}));
    assert_eq!(result(&fresh)["deleted"], id);
    drop(client);
    drop(daemon);
}

#[test]
fn an_mcp_prompt_delete_requires_a_usable_read_stamp() {
    let fixture = Fixture::new("required-delete-stamp");
    let daemon = fixture.start_daemon();
    let mut client = fixture.connect("operator");
    let created = client.call("prompt.create", json!({"name":"Held prompt", "category":"review", "body":"Held body"}));
    let id = result(&created)["id"].as_str().unwrap().to_string();
    for stamp in [None, Some(Value::Null), Some(json!("1")), Some(json!(true)), Some(json!(1.5))] {
        let mut args = json!({"id":id});
        if let Some(stamp) = stamp { args["updated_at"] = stamp; }
        let deleted = client.call("prompt.delete", args);
        let held = client.call("prompt.get", json!({"id":id}));
        assert_eq!(result(&held)["body"], "Held body");
        assert!(refusal(&deleted).contains("updated_at"), "{deleted}");
        assert_eq!(deleted["error"]["code"], -32602);
    }
    drop(client);
    drop(daemon);
}

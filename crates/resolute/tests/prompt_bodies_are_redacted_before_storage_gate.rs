mod common;
#[path = "common/mcp.rs"]
mod mcp_client;

use common::{Fixture, BIN};
use mcp_client::Client;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

fn page(fixture: &Fixture, action: &str, args: Value) -> Value {
    let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    writeln!(&stream, "{}", json!({"type":"store", "store":"prompts", "action":action, "args":args})).unwrap();
    for line in BufReader::new(&stream).lines() {
        let frame: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if frame["type"] == "error" { panic!("{frame}"); }
        if frame["type"] == "reply" { return frame["data"].clone(); }
    }
    panic!("the store did not answer");
}

fn mcp(fixture: &Fixture, trust: &str, tools: &[&str]) -> Client {
    let mut generate = vec!["mcp", "server", "token", "generate", "--trust", trust];
    let named = tools.join(",");
    if !tools.is_empty() {
        generate.extend(["--tools", named.as_str()]);
    }
    let made = fixture.cli_at_terminal(&generate);
    assert!(made.ok, "{}", made.all());
    let token = made.stdout.lines().map(str::trim).find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit())).unwrap();
    let mut client = Client::connect_paced(&fixture.home().join("mcp.sock"));
    let hello = client.authenticate(token, "library-redaction-gate");
    assert_eq!(hello["result"]["trust"], trust, "{hello}");
    client
}

#[test]
fn every_prompt_writer_stores_the_body_each_reader_is_allowed_to_see() {
    let fixture = Fixture::new("prompt-storage-redaction");
    let configured = "opaque-library-value-with-no-key-pattern";
    let patterned = format!("sk-{}", "r".repeat(32));
    fixture.write_config(&format!("[daemon]\nshutdown_grace_secs = 1\n[mcp_server]\nenabled = true\n[secrets]\nservice_token = \"{configured}\"\n"));
    let _daemon = fixture.start_daemon();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !fixture.home().join("mcp.sock").exists() {
        assert!(Instant::now() < deadline, "the MCP socket did not open");
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut writer = mcp(&fixture, "operator", &[]);
    let mut prompt_reader = mcp(&fixture, "limited", &[resolute::mcp::PROMPT_LIBRARY_TOOL]);
    for action in ["list", "get"] {
        assert_eq!(resolute::daemon::levels::a_store_action_needs("prompts", action), resolute::daemon::levels::Level::Read);
    }
    std::fs::create_dir_all(fixture.home().join("prompts")).unwrap();
    let db = rusqlite::Connection::open(fixture.home().join("prompts/library.db")).unwrap();
    let ordinary = "  Review this paragraph.\nKeep its spacing and café.\n";
    let secret = format!("Use {patterned} and {configured}.\n");
    let mut failures = Vec::new();
    for door in ["terminal", "page", "mcp"] {
        for (case, body) in [("secret", secret.as_str()), ("ordinary", ordinary)] {
            let name = format!("{door}-{case}");
            let id = match door {
                "terminal" => {
                    let out = fixture.cli(&["prompt", "new", &name, "--category", "checks", "--body", body]);
                    assert!(out.ok, "{}", out.all());
                    db.query_row("SELECT id FROM prompts WHERE name=?1", [&name], |row| row.get::<_, i64>(0)).unwrap()
                }
                "page" => page(&fixture, "create", json!({"name":name, "category":"checks", "body":body}))["id"].as_i64().unwrap(),
                _ => {
                    let out = writer.call("prompt.create", json!({"name":name, "category":"checks", "body":body}));
                    out["result"]["id"].as_str().unwrap_or_else(|| panic!("{out}")).parse::<i64>().unwrap()
                }
            };
            for operation in ["create", "update"] {
                if operation == "update" {
                    match door {
                        "terminal" => {
                            let out = fixture.cli(&["prompt", "edit", &id.to_string(), "--body", body]);
                            assert!(out.ok, "{}", out.all());
                        }
                        "page" => {
                            let read = page(&fixture, "get", json!({"id":id}));
                            page(&fixture, "update", json!({"id":id, "name":name, "category":"checks", "body":body, "version":read["version"]}));
                        }
                        _ => { let read = writer.call("prompt.get", json!({"id":id.to_string()})); let out = writer.call("prompt.update", json!({"id":id.to_string(), "updated_at":read["result"]["updated_at"], "body":body})); assert!(out.get("error").is_none(), "{out}"); }
                    }
                }
                let stored: String = db.query_row("SELECT body FROM prompts WHERE id=?1", [id], |row| row.get(0)).unwrap();
                let mut reads = vec![("database", stored)];
                reads.push(("page get", page(&fixture, "get", json!({"id":id}))["body"].as_str().unwrap().to_string()));
                let listed = page(&fixture, "list", json!({}));
                reads.push(("page list", listed["prompts"].as_array().unwrap().iter().find(|row| row["id"] == id).unwrap()["body"].as_str().unwrap().to_string()));
                let got = prompt_reader.call("prompt.get", json!({"id":id.to_string()}));
                reads.push(("limited get", got["result"]["body"].as_str().unwrap_or_else(|| panic!("{got}")).to_string()));
                let listed = prompt_reader.call("prompt.list", json!({}));
                reads.push(("limited list", listed["result"]["prompts"].as_array().unwrap().iter().find(|row| row["id"].as_str() == Some(&*id.to_string())).unwrap()["body"].as_str().unwrap().to_string()));
                let mut expected = None;
                for (reader, read) in reads {
                    let clean = if case == "secret" { !read.contains(configured) && !read.contains(&patterned) && read.contains("[REDACTED:") } else { read == ordinary };
                    let same = expected.as_ref().is_none_or(|held| held == &read);
                    if !clean || !same { failures.push(format!("{door} {operation} {case}: {reader} returned an unsafe or different body")); }
                    eprintln!("{door} {operation} {case}, {reader}: {}", if clean && same { "accepted safe stored body" } else { "body check refused" });
                    expected.get_or_insert(read);
                }
                let id_text = id.to_string();
                for args in [vec!["prompt", "show", id_text.as_str(), "--json"], vec!["prompt", "list", "--json"]] {
                    let out = std::process::Command::new(BIN).args(args).current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home()).env("NO_COLOR", "1").stdin(std::process::Stdio::null()).output().unwrap();
                    assert!(out.status.success());
                    let shown = String::from_utf8(out.stdout).unwrap();
                    let row: Value = serde_json::from_str(&shown).unwrap();
                    if row.get("body").is_some() && row["body"].as_str() != expected.as_deref() {
                        failures.push(format!("{door} {operation}: terminal show returned a different body"));
                    }
                    eprintln!("{door} {operation} {case}, terminal JSON read: {}", if row.get("body").is_none() || row["body"].as_str() == expected.as_deref() { "accepted safe display" } else { "body check refused" });
                    if shown.contains(configured) || shown.contains(&patterned) { failures.push(format!("{door} {operation}: terminal display exposed a secret")); }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

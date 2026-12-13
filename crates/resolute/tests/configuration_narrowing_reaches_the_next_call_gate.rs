mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use common::{FakeProvider, Fixture, Reply, events_of};
use serde_json::json;

fn run_pair(tag: &str, before: &str, after: &str, tool: &str, args: serde_json::Value, answers: &str) -> (Fixture, String) {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool(tool, &args.to_string()),
        Reply::tool(tool, &args.to_string()),
        Reply::text("Finished."),
    ]);
    let replacement = fixture.root.join("replacement.toml");
    let script = fixture.root.join("narrow.sh");
    let marker = fixture.root.join("changed");
    std::fs::write(&script, format!("#!/bin/sh\nif test ! -e '{}'; then cp '{}' '{}'; touch '{}'; fi\n", marker.display(), replacement.display(), fixture.home().join("config.toml").display(), marker.display())).unwrap();
    let shared = format!("\n[model]\nbackend = 'custom'\nid = 'test/model'\nbase_url = '{}'\napi_key = 'fixture-token'\n[hooks.custom.narrow]\nevent = 'post_tool_result'\ncommand = 'sh {}'\n", provider.base_url(), script.display());
    fixture.write_config(&format!("{before}{shared}"));
    std::fs::write(&replacement, format!("{after}{shared}")).unwrap();
    let run = fixture.cli_stdin(&["run", "--no-setup", "Do the two calls."], answers);
    assert!(marker.exists(), "the first call never changed the configuration: {}", run.all());
    assert!(run.all().contains("Finished."), "the model did not finish: {}", run.all());
    (fixture, run.all())
}

fn configuration_disk_available() -> bool {
    let scratch = resolute::storage::scratch::root();
    if enforcement::free_bytes(&scratch) < 10_500_000_000 {
        enforcement::stood_down("configuration narrowing runtime", Some("scratch has less than 10.5 GB free"), "this gate after the operator frees scratch space");
        return false;
    }

    true
}

#[test]
fn removing_a_standing_grant_asks_about_the_next_call() {
    let (fixture, said) = run_pair("standing-narrow", "[[grants]]\ntool = 'Write'\nscope = 'write:./**'\n", "", "Write", json!({"path":"out.txt","content":"value"}), "n\nn\n");
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    assert_eq!(results.len(), 2, "{said} {results:?}");
    assert_eq!(results[0]["payload"]["success"], true, "the original grant did not allow the control call: {results:?}");
    assert_eq!(results[1]["payload"]["success"], false, "a removed standing grant still allowed the next call: {results:?}");
    assert!(!events_of(&events, "perm_request").is_empty(), "the next call was never asked about: {said}");
}

#[test]
fn removing_a_shell_command_asks_about_the_next_call() {
    let grant = "[[grants]]\ntool = 'Bash'\nscope = 'evidence:./**'\n";
    let (fixture, said) = run_pair("shell-narrow", &format!("{grant}[bash_allowlist]\ncommands = ['echo']\n"), &format!("{grant}[bash_allowlist]\ncommands = ['ls']\n"), "Bash", json!({"command":"echo value"}), "n\nn\n");
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    assert_eq!(results.len(), 2, "{said} {results:?}");
    assert_eq!(results[0]["payload"]["success"], true, "the original allowlist did not allow the control call: {results:?}");
    assert_eq!(results[1]["payload"]["success"], false, "a removed shell command still allowed the next call: {results:?}");
    assert!(!events_of(&events, "perm_request").is_empty(), "the next call was never asked about: {said}");
}

#[test]
fn removing_a_network_destination_refuses_the_next_call() {
    use std::io::Write;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for incoming in listener.incoming().take(2) {
            let mut stream = incoming.unwrap();
            common::read_http_request(&mut stream);
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\nConnection: close\r\n\r\nvalue").unwrap();
        }
    });
    let (fixture, said) = run_pair("network-narrow", &format!("[network]\negress_allowlist = ['127.0.0.1:{port}']\n"), "[network]\negress_allowlist = []\n", "WebFetch", json!({"url":format!("http://127.0.0.1:{port}/page")}), "n\nn\n");
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    assert_eq!(results.len(), 2, "{said} {results:?}");
    assert_eq!(results[0]["payload"]["success"], true, "the original destination did not allow the control call: {results:?}");
    assert_eq!(results[1]["payload"]["success"], false, "a removed destination still allowed the next call: {results:?}");
    assert!(results[1]["payload"]["error"].as_str().unwrap_or_default().contains("allowlist"), "the next call failed for a different reason: {results:?}");
}

#[test]
fn enabling_the_sandbox_filters_the_next_call() {
    if !configuration_disk_available() { return; }
    let grant = "[[grants]]\ntool = 'Bash'\nscope = 'evidence:./**'\n[bash_allowlist]\ncommands = ['unshare', 'echo']\n";
    let (fixture, said) = run_pair("sandbox-narrow", &format!("sandbox = false\n{grant}"), &format!("sandbox = true\n{grant}"), "Bash", json!({"command":"echo control > sandbox-control; unshare -U true; echo rc=$?"}), "y\ny\n");
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    assert_eq!(results.len(), 2, "{said} {results:?}");
    assert_eq!(events_of(&events, "perm_request").len(), 2, "both write controls must be answered by the operator: {events:?}");
    for result in &results {
        assert_eq!(result["action_class"], "write", "the sandbox-setting control must not be Evidence: {result}");
    }
    assert_eq!(std::fs::read_to_string(fixture.project().join("sandbox-control")).unwrap(), "control\n");
    let filtered = format!("rc={}", 128 + libc::SIGSYS);
    let first = results[0]["payload"]["result"]["stdout"].as_str().unwrap_or_default();
    let second = results[1]["payload"]["result"]["stdout"].as_str().unwrap_or_default();
    assert!(first.contains("rc=") && !first.contains(&filtered), "the sandbox-off control did not run without the filter: {results:?}");
    assert!(second.contains(&filtered), "enabling the sandbox did not filter the next call: {results:?}");
    eprintln!("Answered write measured: sandbox off lacks syscall filter; next call with sandbox on is filtered");
}

#[test]
fn unanswered_evidence_stays_filtered_when_the_sandbox_setting_changes() {
    if !configuration_disk_available() { return; }
    let grant = "[[grants]]\ntool = 'Bash'\nscope = 'evidence:./**'\n[bash_allowlist]\ncommands = ['unshare', 'echo']\n";
    let (fixture, said) = run_pair("evidence-sandbox-narrow", &format!("sandbox = false\n{grant}"), &format!("sandbox = true\n{grant}"), "Bash", json!({"command":"unshare -U true; echo rc=$?"}), "");
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    assert_eq!(results.len(), 2, "{said} {results:?}");
    assert!(events_of(&events, "perm_request").is_empty(), "the bounded Evidence control was asked instead of run: {events:?}");
    let filtered = format!("rc={}", 128 + libc::SIGSYS);
    for result in results {
        assert_eq!(result["action_class"], "evidence", "the control lost its Evidence classification: {result}");
        assert!(result["payload"]["result"]["stdout"].as_str().unwrap_or_default().contains(&filtered), "unanswered Evidence lost its syscall filter: {result}");
    }
    eprintln!("Unanswered Evidence measured: syscall filter held with sandbox off and on");
}

#[test]
fn a_mode_change_does_not_restore_a_removed_shell_command() {
    let fixture = Fixture::new("mode-after-shell-restriction");
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &json!({"command":"echo value"}).to_string()),
        Reply::text("First turn complete."),
        Reply::tool("Bash", &json!({"command":"echo value"}).to_string()),
        Reply::text("Finished."),
    ]);
    let replacement = fixture.root.join("replacement.toml");
    let script = fixture.root.join("narrow.sh");
    let marker = fixture.root.join("changed");
    std::fs::write(&script, format!("#!/bin/sh\nif test ! -e '{}'; then cp '{}' '{}'; touch '{}'; fi\n", marker.display(), replacement.display(), fixture.home().join("config.toml").display(), marker.display())).unwrap();
    let shared = format!("[[grants]]\ntool = 'Bash'\nscope = 'evidence:./**'\n[model]\nbackend = 'custom'\nid = 'test/model'\nbase_url = '{}'\napi_key = 'fixture-token'\n[hooks.custom.narrow]\nevent = 'post_tool_result'\ncommand = 'sh {}'\n", provider.base_url(), script.display());
    fixture.write_config(&format!("{shared}[bash_allowlist]\ncommands = ['echo']\n"));
    std::fs::write(&replacement, format!("{shared}[bash_allowlist]\ncommands = ['ls']\n")).unwrap();
    let mode = fixture.home().join("modes/careful");
    std::fs::create_dir_all(&mode).unwrap();
    std::fs::write(mode.join("resolute.toml"), "[mode]\nname = 'careful'\nversion = '1.0.0'\nsummary = 'A mode'\nlicense = 'AGPL-3.0'\n[layers]\nfull = 'full.md'\n[policy]\nenforce_gates = []\n").unwrap();
    std::fs::write(mode.join("full.md"), "Work carefully.\n").unwrap();
    let run = fixture.cli_stdin(&["run", "--no-setup", "First call."], "/mode careful\nSecond call.\nn\nn\n");
    let events = fixture.events();
    assert!(marker.exists(), "the control call did not narrow configuration: {}", run.all());
    assert!(!events_of(&events, "mode_change").is_empty(), "the mode never changed: {}", run.all());
    let results = events_of(&events, "tool_result");
    assert_eq!(results.len(), 2, "{} {results:?}", run.all());
    assert_eq!(results[0]["payload"]["success"], true, "the initial control call did not run: {results:?}");
    assert_eq!(results[1]["payload"]["success"], false, "a mode change restored the removed command: {results:?}");
    assert!(!events_of(&events, "perm_request").is_empty(), "the removed command was never asked about: {}", run.all());
}

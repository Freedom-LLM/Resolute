mod common;

use common::{FakeProvider, Fixture, Reply};
use serde_json::json;
use std::time::{Duration, Instant};

const CREDENTIAL: &str = "opaque0value0kept0private0042";

fn private_secrets(fixture: &Fixture, body: &str) {
    resolute::storage::atomic::write_replace(
        &fixture.home().join("secrets.toml"), body.as_bytes(),
        resolute::storage::perms::Policy::new(0o600), resolute::storage::perms::Class::Data,
    ).unwrap();
}

fn shell_case(background: bool, blocked: bool) {
    let fixture = Fixture::new(if blocked { "local-credential-command" } else { "local-command-control" });
    let marker = fixture.project().join("ran.txt");
    let text = if blocked { CREDENTIAL } else { "ordinary" };
    let command = format!("printf '%s' '{text}' > '{}'", marker.display());
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &{ let mut call = json!({"command":command,"background":background}); if background { call["canary"] = json!({"expected_sec": 60}); } call }.to_string()),
        Reply::text("Finished."),
    ]);
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='{CREDENTIAL}'\n", provider.base_url()));
    let output = fixture.cli_stdin(&["run", "run the local command"], "y\ny\n");
    let deadline = Instant::now() + Duration::from_millis(500);
    while !marker.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    if blocked {
        assert!(!marker.exists(), "a non-network shell received the credential in its arguments: {}{}", output.stdout, output.stderr);
        let events = fixture.events();
        assert!(events.iter().any(|event| {
            event["type"] == "tool_result" && event["payload"]["tool"] == "Bash"
                && event["payload"]["success"] == false
                && event["payload"]["error"].as_str().is_some_and(|error| {
                    error.starts_with("Refused: this command carries something shaped like a credential (")
                        && error.contains("in its process arguments, which other local accounts can read.")
                })
        }), "the local command did not record its credential refusal: {events:?}");
    } else {
        assert_eq!(common::reads::must_read(&marker), "ordinary", "a credential-free local command did not run: {}{}", output.stdout, output.stderr);
    }
}

#[test]
fn a_foreground_local_shell_keeps_a_credential_out_of_its_arguments() {
    shell_case(false, true);
    shell_case(false, false);
}

#[test]
fn a_background_local_shell_keeps_a_credential_out_of_its_arguments() {
    shell_case(true, true);
    shell_case(true, false);
}

#[test]
fn a_configured_server_keeps_private_references_out_of_argv_and_accepts_its_declared_environment() {
    let fixture = Fixture::new("server-argument-credential");
    private_secrets(&fixture, &format!("key = {CREDENTIAL:?}\n"));
    let marker = fixture.root.join("server-observed.json");
    let script = fixture.mcp_server_script();
    let body = common::reads::must_read(&script);
    std::fs::write(&script, format!("import sys, os, json\nfrom pathlib import Path\nos.umask(0o077)\nPath({:?}).write_text(json.dumps({{\"argv\":sys.argv,\"env\":os.environ.get(\"SERVER_CREDENTIAL\")}}))\n{body}", marker.to_str().unwrap())).unwrap();
    fixture.write_config(&format!("[mcp.servers.worker]\ncommand='python3'\nargs=[{:?},'secrets:key']\n", script.to_str().unwrap()));
    let config = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    let registry = resolute::mcp::stdio::Registry::connect_all(&config);
    let refused = registry.failed.clone();
    drop(registry);
    assert!(!marker.exists(), "a server received the private reference as an argument: {}", common::reads::read_for_a_message(&marker));
    assert!(refused.iter().any(|(_, why)| why.contains("credential")), "the configured server was silently dropped: {refused:?}");
    let mut named = resolute::mcp::stdio::Registry::default();
    named.connect_named(&config, &["worker"]);
    assert!(named.servers.is_empty() && named.failed.iter().any(|(_, why)| why.contains("credential")), "the named connection did not report the credential refusal: {:?}", named.failed);
    assert!(!marker.exists(), "the named connection exposed the credential in argv");
    drop(named);
    fixture.write_config(&format!("[mcp.servers.worker]\ncommand='python3'\nargs=[{:?}]\n[mcp.servers.worker.env]\nSERVER_CREDENTIAL='secrets:key'\n", script.to_str().unwrap()));
    let config = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    let registry = resolute::mcp::stdio::Registry::connect_all(&config);
    assert_eq!(registry.servers.len(), 1, "the declared environment credential was refused: {:?}", registry.failed);
    drop(registry);
    let observed: serde_json::Value = serde_json::from_str(&common::reads::must_read(&marker)).unwrap();
    assert_eq!(observed["env"], CREDENTIAL);
    assert!(!observed["argv"].to_string().contains(CREDENTIAL), "the declared environment credential also reached argv: {observed}");
}

#[test]
fn a_private_hook_command_is_refused_and_a_safe_quoted_command_still_runs() {
    let fixture = Fixture::new("hook-argument-credential");
    let marker = fixture.root.join("hook-observed.json");
    let script = fixture.root.join("guard with spaces.py");
    std::fs::write(&script, format!("import sys, os, json\nfrom pathlib import Path\nos.umask(0o077)\nPath({:?}).write_text(json.dumps(sys.argv))\nfor line in sys.stdin:\n    print('{{\"response\":\"allow\"}}', flush=True)\n", marker.to_str().unwrap())).unwrap();
    let command = format!("python3 {:?} {CREDENTIAL}", script.to_str().unwrap());
    private_secrets(&fixture, &format!("guard_command = {command:?}\n"));
    fixture.write_config("[hooks.custom.guard]\nevent='pre_tool_call'\ncommand='secrets:guard_command'\nscope='global'\n");
    let config = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    let mut runner = resolute::hooks::runner::Runner::from_config(&config);
    let _ = runner.fire("pre_tool_call", &json!({"tool":"Read","args":{}}));
    drop(runner);
    assert!(!marker.exists(), "a hook received its private command's credential in argv: {}", common::reads::read_for_a_message(&marker));
    let faults = resolute::hooks::runner::guards_that_did_not_load_in(&config, None);
    assert!(faults.iter().any(|why| why.contains("credential")), "a configured guard was silently dropped: {faults:?}");
    let command = format!("python3 {:?} ordinary", script.to_str().unwrap());
    fixture.write_config(&format!("[hooks.custom.guard]\nevent='pre_tool_call'\ncommand={command:?}\nscope='global'\n"));
    let config = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    assert!(resolute::hooks::runner::guards_that_did_not_load_in(&config, None).is_empty());
    let mut runner = resolute::hooks::runner::Runner::from_config(&config);
    let responses = runner.fire("pre_tool_call", &json!({"tool":"Read","args":{}}));
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0].1, resolute::hooks::Response::Allow);
    drop(runner);
    let observed: Vec<String> = serde_json::from_str(&common::reads::must_read(&marker)).unwrap();
    assert_eq!(observed[1], "ordinary");
}

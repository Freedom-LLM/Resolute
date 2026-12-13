mod common;

use common::Fixture;
use resolute::cli::doctor::{DaemonState, Env, Probe, Reach, Status};
use resolute::install::requirements::{Arch, Kernel, Survey};

const CREDENTIAL: &str = "local0credential0kept0private0064";

struct Offline;
impl Probe for Offline {
    fn daemon(&self) -> DaemonState { DaemonState::Down }
    fn resolve(&self, _: Option<&str>) -> Reach { Reach::NothingToReach }
    fn takes_a_connection(&self, _: Option<(&str, u16)>) -> Reach { Reach::NothingToReach }
    fn mcp(&self) -> (usize, usize) { (0, 0) }
}

#[test]
fn doctor_names_each_credential_argument_without_printing_the_credential() {
    let fixture = Fixture::new("");
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='http://127.0.0.1:1'\napi_key='{CREDENTIAL}'\n[mcp.servers.worker]\ncommand='/bin/echo'\nargs=['{CREDENTIAL}']\n[hooks.custom.guard]\nevent='pre_tool_call'\ncommand='/bin/echo {CREDENTIAL}'\nscope='global'\n"));
    let config = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    let survey = Survey { arch: Arch::X86_64, ram_bytes: Some(8 << 30), free_disk_bytes: Some(40 << 30), cores: 4, sse42: Some(true), kernel: Kernel { release: Some("6.0".into()), user_namespaces: false, mount_namespaces: false, network_namespaces: false, pid_namespaces: false, seccomp: false } };
    let rows = resolute::cli::doctor::run(&Env { layout: &resolute::storage::Layout::at(fixture.home()), project_root: &fixture.root, config: Ok(&config), survey: &survey, probe: &Offline });
    let row = rows.iter().find(|row| row.check.name == "Process argument privacy").expect("doctor has no process-argument privacy finding");
    assert_eq!(row.status, Status::Red);
    assert!(row.current.contains("worker") && row.current.contains("guard"), "{}", row.current);
    assert!(row.current.contains("refused") && row.current.contains("env") && row.current.contains("private credential file"), "{}", row.current);
    assert!(!row.current.contains(CREDENTIAL), "doctor printed the credential");
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='http://127.0.0.1:1'\napi_key='{CREDENTIAL}'\n[mcp.servers.worker]\ncommand='/bin/echo'\nargs=['ordinary']\n[mcp.servers.worker.env]\nSERVER_CREDENTIAL='{CREDENTIAL}'\n[hooks.custom.guard]\nevent='pre_tool_call'\ncommand='/bin/true'\nscope='global'\n"));
    let safe = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    let rows = resolute::cli::doctor::run(&Env { layout: &resolute::storage::Layout::at(fixture.home()), project_root: &fixture.root, config: Ok(&safe), survey: &survey, probe: &Offline });
    let row = rows.iter().find(|row| row.check.name == "Process argument privacy").unwrap();
    assert_eq!(row.status, Status::Green, "{}", row.current);
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='http://127.0.0.1:1'\napi_key='{CREDENTIAL}'\n[mcp.servers.worker]\ncommand='python3'\nargs=['--token_file=/etc/x/guard_token']\n[hooks.custom.guard]\nevent='pre_tool_call'\ncommand='python3 guard.py --token_file=/etc/x/guard_token'\nscope='global'\n"));
    let files = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    let rows = resolute::cli::doctor::run(&Env { layout: &resolute::storage::Layout::at(fixture.home()), project_root: &fixture.root, config: Ok(&files), survey: &survey, probe: &Offline });
    let row = rows.iter().find(|row| row.check.name == "Process argument privacy").unwrap();
    assert_eq!(row.status, Status::Green, "the declared credential files were called refused: {}", row.current);
}

#[test]
fn config_check_names_the_same_credential_arguments_without_their_values() {
    let fixture = Fixture::new("");
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='http://127.0.0.1:1'\napi_key='{CREDENTIAL}'\n[mcp.servers.worker]\ncommand='/bin/echo'\nargs=['{CREDENTIAL}']\n[hooks.custom.guard]\nevent='pre_tool_call'\ncommand='/bin/echo {CREDENTIAL}'\nscope='global'\n"));
    let out = fixture.cli_stdin(&["config", "check"], "");
    let said = format!("{}\n{}", out.stdout, out.stderr);
    assert!(said.contains("worker") && said.contains("guard"), "{said}");
    assert!(said.contains("not started") && said.contains("not loaded"), "{said}");
    assert!(said.contains("env") && said.contains("private credential file"), "{said}");
    assert!(!said.contains(CREDENTIAL), "config check printed the credential");
}

#[test]
fn doctor_recognizes_resolved_private_references_in_process_arguments() {
    let fixture = Fixture::new("");
    let bytes = format!("key = '{CREDENTIAL}'\nguard_command = '/bin/echo {CREDENTIAL}'\n").into_bytes();
    resolute::storage::atomic::write_replace(&resolute::storage::Layout::at(fixture.home()).secrets(), &bytes, resolute::storage::perms::Policy::new(0o600), resolute::storage::perms::Class::Data).unwrap();
    fixture.write_config("[model]\nbackend='custom'\nid='test/model'\nbase_url='http://127.0.0.1:1'\napi_key='secrets:key'\n[mcp.servers.worker]\ncommand='/bin/echo'\nargs=['secrets:key']\n[hooks.custom.guard]\nevent='pre_tool_call'\ncommand='secrets:guard_command'\nscope='global'\n");
    let config = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    let survey = Survey { arch: Arch::X86_64, ram_bytes: Some(8 << 30), free_disk_bytes: Some(40 << 30), cores: 4, sse42: Some(true), kernel: Kernel { release: Some("6.0".into()), user_namespaces: false, mount_namespaces: false, network_namespaces: false, pid_namespaces: false, seccomp: false } };
    let rows = resolute::cli::doctor::run(&Env { layout: &resolute::storage::Layout::at(fixture.home()), project_root: &fixture.root, config: Ok(&config), survey: &survey, probe: &Offline });
    let row = rows.iter().find(|row| row.check.name == "Process argument privacy").unwrap();
    assert_eq!(row.status, Status::Red);
    assert!(row.current.contains("worker") && row.current.contains("guard"), "{}", row.current);
    assert!(!row.current.contains(CREDENTIAL), "doctor printed a resolved private credential");
}

#[test]
fn daemon_start_reports_each_credential_argument_once_in_log_and_status() {
    let fixture = Fixture::new("");
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='http://127.0.0.1:1'\napi_key='{CREDENTIAL}'\n[daemon]\nshutdown_grace_secs=1\n[mcp.servers.worker]\ncommand='/bin/echo'\nargs=['{CREDENTIAL}']\n[hooks.custom.guard]\nevent='pre_tool_call'\ncommand='/bin/echo {CREDENTIAL}'\nscope='global'\n"));
    let daemon = fixture.start_daemon();
    for _ in 0..2 {
        let status = fixture.cli(&["daemon", "status", "--json"]);
        assert!(status.ok, "{}", status.all());
        let value: serde_json::Value = serde_json::from_str(&status.stdout).unwrap();
        let notices = value["held_out"].as_array().unwrap();
        let said = notices.iter().map(|notice| notice.as_str().unwrap()).collect::<Vec<_>>().join(" ");
        assert!(said.contains("worker") && said.contains("guard") && said.contains("refused"), "{said}");
        assert!(said.contains("env") && said.contains("private credential file"), "{said}");
        assert!(!status.all().contains(CREDENTIAL));
    }
    let plain = fixture.cli(&["daemon", "status"]);
    assert!(plain.ok && plain.stdout.contains("held out: MCP server `worker` will be refused") && plain.stdout.contains("Hook `guard` will be refused"), "{}", plain.all());
    assert!(!plain.all().contains(CREDENTIAL));
    let log = std::fs::read_to_string(resolute::storage::Layout::at(fixture.home()).daemon_log()).unwrap();
    for entry in ["MCP server `worker` will be refused", "Hook `guard` will be refused"] {
        assert_eq!(log.matches(entry).count(), 1, "{log}");
    }
    assert!(!log.contains(CREDENTIAL));
    fixture.stop_daemon();
    drop(daemon);
}

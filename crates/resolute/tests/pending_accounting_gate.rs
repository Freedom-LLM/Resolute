mod common;
use common::Fixture;
use std::time::{Duration, Instant};
use serde_json::json;

struct PendingCleanup<'a> { fixture: &'a Fixture, session: &'a resolute::session::live::LiveSession, id: &'a str }

impl Drop for PendingCleanup<'_> {
    fn drop(&mut self) {
        tool(self.fixture,self.session,"Process",json!({"action":"kill","session_id":self.id}));
        tool(self.fixture,self.session,"Process",json!({"action":"wait","session_id":self.id,"timeout":5}));
    }
}

#[test]
fn unset_limits_are_absent_from_configuration_surfaces() {
    let fixture = Fixture::new("unset-limit-surfaces");
    let shown = fixture.cli(&["config", "show"]);
    assert!(shown.ok, "{}", shown.all());
    for key in ["model_timeout_sec", "mcp_server.call_timeout_secs", "limits.container_build_timeout_secs", "limits.container_action_timeout_secs", "limits.migration_timeout_secs", "limits.tool_wall_time_max_secs", "web.timeout_secs"] {
        let config = config(&fixture, "");
        assert!(config.get(key).is_none(), "{key} still claims a default");
    }
}

#[test]
fn a_pending_call_releases_its_foreground_place_and_is_not_a_success() {
    let fixture = Fixture::new("pending-place");
    let session = session(&fixture);
    let _held = resolute::config::held::hold_for_this_session(&fixture.project(), config(&fixture, ""));
    resolute::tools::exec::limit_concurrent_tool_executions(1);
    let result = tool(&fixture, &session, "Bash", json!({"command": "sleep 9999"}));
    let id = result.result["background_session_id"].as_str().unwrap();
    let _cleanup=PendingCleanup { fixture:&fixture,session:&session,id };
    let ticket = resolute::tools::exec::tickets_for(1).pop().unwrap();
    let free = matches!(&ticket, resolute::tools::exec::SlotTicket::Held(_));
    drop(ticket);
    if !free { tool(&fixture, &session, "Process", json!({"action":"kill","session_id":id})); }
    assert!(free, "the pending call still holds the foreground place");
    assert!(!result.success, "running was reported as completed success");
    let started = Instant::now();
    let answer = tool(&fixture, &session, "Bash", json!({"command": "echo another-answer", "timeout": 2}));
    tool(&fixture, &session, "Process", json!({"action": "kill", "session_id": id}));
    assert!(answer.success, "{:?}", answer.error);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(result.result["notice"].as_str().unwrap().contains("background_session_id"));
    let done = tool(&fixture, &session, "Process", json!({"action":"wait","session_id":id,"timeout":5}));
    assert!(!done.success);
}

#[test]
fn a_model_notice_is_kept_in_the_session_record() {
    let provider = common::FakeProvider::start_holding(vec![common::Reply::text("The answer survived.")], 0, Duration::from_secs(61));
    let fixture = Fixture::new("model-notice-record");
    fixture.write_config(&format!("model_max_retries = 0\n[dashboard]\nenabled = false\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n", provider.base_url()));
    let result = fixture.cli_stdin(&["run", "wait for the answer"], "/end\n");
    assert!(result.ok, "the client ended with {:?} (None is a signal):\n{}", result.code, result.all());
    let events = fixture.events();
    let event = events.iter().find(|event| event["type"] == "call_notice" && event["payload"]["kind"] == "model").expect("no model notice in the record");
    assert_eq!(event["payload"]["kind"], "model");
    assert_eq!(event["payload"]["after_secs"], 60);
}

fn session(fixture: &Fixture) -> resolute::session::live::LiveSession {
    let layout = resolute::storage::Layout::at(fixture.home());
    resolute::storage::tree::ensure(&layout).unwrap();
    resolute::session::live::LiveSession::start(&layout, resolute::storage::perms::Policy::default(), 4096, &fixture.project().display().to_string(), "test/model", Default::default(), None, None, None, None).unwrap()
}

fn tool(fixture: &Fixture, session: &resolute::session::live::LiveSession, name: &str, args: serde_json::Value) -> resolute::tools::exec::Outcome {
    resolute::sandbox::kill::own_processes_as(session.id());
    let egress = resolute::security::egress::Allowlist::default();
    let project = fixture.project().display().to_string();
    let context = resolute::tools::exec::SessionContext { operator_answered: false, unconfined_rebel_lift: false, evidence: false, canary_control: None, message_approval: None,
        layout: session.layout(), project_path: &project, session_id: session.id(), call_id: "",
        policy: session.policy(), agent: None, seq: session.last_seq(), project: None,
        reporting_enabled: false, queue_limits: Default::default(), egress: &egress,
        sandbox: false, granted_paths: Vec::new(),
    };
    resolute::tools::exec::run_on_ticket(resolute::tools::exec::tickets_for(1).pop().unwrap(), name, &args, &fixture.project(), Some(&context), resolute::sandbox::run::Waiver::None)
}

fn config(fixture: &Fixture, text: &str) -> resolute::config::Config {
    fixture.write_config(text);
    resolute::config::load(&resolute::config::load::Paths {
        system_dir: fixture.root.join("system"), user_dir: fixture.home(), project_dir: fixture.project().join(".resolute"),
    }).unwrap()
}


#[test]
fn every_tool_explains_how_to_receive_a_pending_answer() {
    for tool in resolute::tools::surface::declared() {
        let description = tool["function"]["description"].as_str().unwrap();
        for field in ["background_session_id", "result_path", "status", "Process"] {
            assert!(description.contains(field), "{} omits {field}", tool["function"]["name"]);
        }
    }
}

#[test]
fn a_running_stub_distinguishes_a_restart_from_a_wrong_id() {
    let fixture = Fixture::new("pending-restart");
    let session = session(&fixture);
    let directory = session.layout().session(session.id()).join("pending_tools");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("pending_restart.json"), json!({"status":"running","tool":"Bash"}).to_string()).unwrap();
    let answer = tool(&fixture, &session, "Process", json!({"action":"poll","session_id":"pending_restart"}));
    assert!(!answer.success);
    assert!(answer.error.unwrap().contains("daemon stopped"));
}

#[test]
fn relay_defaults_do_not_supply_a_deadline_but_written_limits_do() {
    let fixture=Fixture::new("relay-notice-contract");
    let text="[[mcp_relay]]\nsource=\"one\"\ntarget=\"two\"\nenabled=true\nallowed_tools=[\"*\"]\n";
    let cfg=config(&fixture,text);
    let rules=resolute::mcp::broker::rules(&cfg);
    let now=Instant::now();
    assert_eq!(resolute::mcp::broker::relay_deadline(&rules[0],now,now),None);
    let limited=config(&fixture,&format!("{text}leg_timeout_sec=2\n"));
    assert_eq!(resolute::mcp::broker::relay_deadline(&resolute::mcp::broker::rules(&limited)[0],now,now),Some(now+Duration::from_secs(2)));
}

#[test]
fn a_plugin_manifest_distinguishes_an_unset_limit_from_a_written_one() {
    let text="[plugin]\nname=\"local-tool\"\nversion=\"1.0.0\"\n[command]\nexec=\"tool\"\n";
    let unset=resolute::plugin::manifest::load("tool",text,env!("CARGO_PKG_VERSION")).unwrap();
    assert_eq!(unset.manifest.command.timeout_sec,0);
    let set=resolute::plugin::manifest::load("tool",&format!("{text}timeout_sec=2\n"),env!("CARGO_PKG_VERSION")).unwrap();
    assert_eq!(set.manifest.command.timeout_sec,2);
}

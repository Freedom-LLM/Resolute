mod common;

use common::{FakeProvider, Fixture, Reply, processes, reads};
use resolute::storage::{Layout, perms::Policy};
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};

const SECRET: &str = "cedar-meadow-credential-87421";

fn drive(kind: &str) {
    let fixture = Fixture::new("secondary-text");
    let provider = FakeProvider::start(vec![Reply::text("Finished.")]);
    let credential = if kind == "wake" { "wakes in the last minute" } else { SECRET };
    fixture.write_config(&format!("model_max_retries = 0\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"{credential}\"\n", provider.base_url()));
    std::fs::create_dir_all(fixture.project().join(".resolute")).expect("project config directory");
    std::fs::write(fixture.project().join(".resolute/config.toml"), "max_turns = 4\n").expect("project configuration");
    std::fs::create_dir_all(fixture.root.join(".resolute")).expect("unrelated process config directory");
    std::fs::write(fixture.root.join(".resolute/config.toml"), "not valid = = toml").expect("process configuration that must not be read");
    let child = processes::Owned::adopt(Command::new("timeout")
        .args(["--kill-after=2", "35"])
        .arg(std::env::current_exe().expect("test executable"))
        .args(["--exact", "producer_driver", "--ignored", "--nocapture"])
        .env("RESOLUTE_HOME", fixture.home())
        .env("SECONDARY_TEXT_CASE", kind)
        .env("SECONDARY_TEXT_PROJECT", fixture.project())
        .current_dir(if kind == "chronicle" { fixture.project() } else { fixture.root.clone() })
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("bounded producer driver"));
    let output = child.output().expect("producer output");
    println!("CASE {kind}\n{}\n{}", String::from_utf8_lossy(&output.stdout).replace("test result:", "child summary:"), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "producer driver failed for {kind}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed"),
        "the case `{kind}` ran no driver, so it measured nothing"
    );
}

#[test]
fn an_automation_audit_uses_its_project_credential_not_the_process_directory() { drive("fired"); }

#[test]
fn a_refused_automation_audit_uses_the_same_project_policy() { drive("refused"); }

#[test]
fn a_raw_chronicle_copy_is_named_raw_and_its_audit_record_is_configured() { drive("chronicle"); }

#[test]
fn the_agent_index_is_faithful_private_runtime_state() { drive("index"); }

#[test]
fn governance_notice_text_uses_the_waking_projects_policy() { drive("notice"); }

#[test]
fn a_paced_agent_wake_redacts_its_notice_and_admission_log() { drive("wake"); }

#[test]
fn queued_instructions_and_task_assignments_are_faithful_and_private() {
    let fixture = Fixture::new("faithful-delivery");
    let layout = Layout::at(fixture.home());
    let message = resolute::agents::comms::Message { approval: None,
        from: "sender".into(), to: "worker".into(), content: SECRET.into(),
        message_type: resolute::agents::comms::MessageType::Delegation,
        priority: 0, platform_origin: false, sent_from_session: None,
    };
    let mut queue = resolute::agents::bus::Queue::new();
    queue.push(message.clone(), 1, &Default::default());
    queue.save(&layout, "worker", Policy::default()).expect("save faithful message");
    let delivered = resolute::agents::bus::Queue::load(&layout, "worker").drain();
    assert_eq!(delivered[0].message, message, "delivery altered an instruction");
    let path = resolute::agents::bus::queue_path(&layout, "worker").expect("queue path");
    assert_eq!(std::fs::metadata(path).expect("queue mode").permissions().mode() & 0o777, 0o600);
    let assignment = resolute::agents::team::TaskAssignment {
        task_id: "task-one".into(), assigner: "sender".into(), assignee: "worker".into(),
        description: SECRET.into(), priority: 0, deadline: None,
    };
    let record = resolute::agents::tasks::TaskRecord::assigned(&assignment, None, "2026-01-01T00:00:00Z");
    let index = layout.tasks().join(resolute::agents::tasks::INDEX_FILE);
    resolute::agents::tasks::record_assigned_held(&index, &record, Policy::default()).expect("save assignment");
    let completion = resolute::agents::team::TaskCompletion { task_id: assignment.task_id.clone(), agent: "worker".into(), success: true, result: SECRET.into() };
    resolute::agents::tasks::record_completed(&index, &completion, "2026-01-01T00:01:00Z", Policy::default()).expect("save result");
    let recovered = resolute::agents::tasks::try_load(&index).expect("read faithful task");
    assert_eq!(recovered[0].description, SECRET);
    assert_eq!(recovered[0].result.as_deref(), Some(SECRET));
    assert!(resolute::agents::orchestration::assignment_user_msg(&assignment).contains(SECRET), "assignment replay changed");
    assert_eq!(std::fs::metadata(&index).expect("task mode").permissions().mode() & 0o777, 0o600);
    println!("queue delivery, task source and completion preserved; files are 0600");
}

#[test]
#[ignore = "invoked once per case by the gates above"]
fn producer_driver() {
    let kind = std::env::var("SECONDARY_TEXT_CASE").expect("a case must be named");
    let layout = Layout::at(std::env::var_os("RESOLUTE_HOME").expect("data root"));
    let project = std::path::PathBuf::from(std::env::var_os("SECONDARY_TEXT_PROJECT").expect("project"));
    let config = resolute::config::load_for_cwd(&project).expect("automation project configuration");
    let credential = if kind == "wake" { "wakes in the last minute" } else { SECRET };
    assert_eq!(config.get("model.api_key").and_then(|entry| entry.node.as_str()), Some(credential), "the configured credential must actually be in force");
    if kind == "wake" {
        let _registry = resolute::daemon::registry::Registry::new(layout.root(), resolute::daemon::perm::Broker::new());
        let mut agent = resolute::agents::builtin::agents().into_iter().next().expect("built-in agent");
        agent.name = "worker".into();
        resolute::agents::index::install(&layout, &agent.name, Policy::default()).expect("install waking agent");
        resolute::agents::index::activate(&layout, &agent.name, Policy::default()).expect("activate agent");
        for _ in 0..30 {
            resolute::agents::index::note_wake(&layout, &agent.name, resolute::agents::wake::epoch_now() * 1000, Policy::default()).expect("reach pacing threshold");
        }
        let waiting = resolute::agents::comms::Message { approval: None,
            from: "operator".into(), to: agent.name.clone(), content: "Check the garden.".into(),
            message_type: resolute::agents::comms::MessageType::Delegation,
            priority: 0, platform_origin: false, sent_from_session: None,
        };
        let mut queue = resolute::agents::bus::Queue::new();
        queue.push(waiting, resolute::agents::wake::epoch_now(), &Default::default());
        queue.save(&layout, &agent.name, Policy::default()).expect("a message waiting for the paced agent");
        let outcome = resolute::agents::wake::on_agent_message(&layout, &project, &agent, "operator", 0);
        println!("PACED WAKE {outcome:?}");
        let path = layout.agents().join("worker/operator-notices.jsonl");
        let notice = reads::must_read(&path);
        assert!(!notice.contains(credential) && notice.contains("REDACTED"), "wake bypassed configured notice redaction: {notice}");
        let log = reads::must_read(&layout.daemon_log());
        assert!(!log.contains(credential), "admission log bypassed policy: {log}");
        return;
    }
    if kind == "notice" {
        let dir = layout.agents().join("worker");
        std::fs::create_dir_all(&dir).expect("agent directory");
        resolute::agents::notices::raise_for_project(&layout, &project, "worker", &format!("Account notice {SECRET}"), Policy::default()).expect("configured notice");
        let path = dir.join("operator-notices.jsonl");
        let text = reads::must_read(&path);
        println!("NOTICE {text}");
        assert!(!text.contains(SECRET) && text.contains("REDACTED"));
        assert_eq!(std::fs::metadata(&path).expect("notice mode").permissions().mode() & 0o777, 0o600);
        let delivered = resolute::agents::notices::take_for(&layout, "worker", Policy::default()).unwrap();
        assert_eq!(delivered.len(), 1, "redaction broke routing");
        assert!(!delivered[0].message().contains(SECRET));
        assert!(!reads::must_read(&layout.daemon_log()).contains(SECRET), "governance log copy leaked");
        assert_eq!(std::fs::metadata(&path).expect("consumed notice mode").permissions().mode() & 0o777, 0o600);
        return;
    }
    if kind == "index" {
        resolute::agents::index::install(&layout, "worker", Policy::default()).expect("register agent");
        resolute::agents::index::record_loaded_version(&layout, "worker", SECRET, Policy::default()).expect("faithful version");
        let path = resolute::agents::index::path(&layout);
        assert!(reads::must_read(&path).contains(SECRET), "runtime identity was silently redacted");
        assert_eq!(std::fs::metadata(&path).expect("index permissions").permissions().mode() & 0o777, 0o600);
        resolute::agents::index::install(&layout, "other", Policy::default()).expect("second agent");
        resolute::agents::index::forget(&layout, "other", Policy::default()).expect("remove second agent");
        assert_eq!(std::fs::metadata(&path).expect("rewritten index permissions").permissions().mode() & 0o777, 0o600);
        assert!(reads::must_read(&path).contains(SECRET));
        println!("faithful index retained credential-shaped version; modes 0600 before and after forget");
        return;
    }
    if kind == "chronicle" {
        let id = "s_12345678";
        std::fs::create_dir_all(layout.session_cache(id)).expect("session cache");
        let hash = resolute::events::log::sha256_hex(SECRET.as_bytes());
        std::fs::write(layout.session_blob(id, &hash), SECRET).expect("original payload");
        let event = serde_json::json!({"seq":0,"ts":"2026-01-01T00:00:00Z","session":id,"type":"model_turn","payload":{"turn":1,"finish_reason":"stop","tokens_in":1,"tokens_out":1,"latency_ms":1,"storage":"spilled","blob_hash":hash}});
        std::fs::write(layout.session_events(id), format!("{event}\n")).expect("historical event");
        let destination = project.join(format!("{SECRET}.json"));
        let written = resolute::chronicle::export::write(&layout, id, &destination, Policy::default()).expect("evidentiary export");
        assert!(written.recorded.is_ok(), "audit event was not recorded");
        let copy = reads::must_read(&destination);
        assert!(copy.contains(SECRET) && copy.contains(&hash), "raw evidence changed");
        assert!(copy.contains("raw evidentiary export") && copy.contains("may contain credentials"), "raw evidence was described as sanitized");
        assert!(!copy.contains("so a recognized credential is not"));
        let log = reads::must_read(&layout.session_events(id));
        assert!(log.contains("record_exported") && !log.contains(SECRET), "configured credential leaked through the export audit event: {log}");
        println!("raw payload and hash preserved; raw notice present; configured audit credential absent\n{log}");
        return;
    }
    let store = resolute::storage::automations::Automations::at(layout.automations(), Policy::default()).expect("automation store");
    let id = store.create(&resolute::storage::automations::Draft {
        name: format!("Task {SECRET}"), instructions: format!("Use {SECRET} and finish."),
        cron: "* * * * *".into(), delivery: "dashboard".into(), enabled: true,
        ..Default::default()
    }).expect("automation");
    let automation = store.get(id).expect("stored automation");
    let lifecycle = resolute::daemon::state::Lifecycle::running();
    let registry = resolute::daemon::registry::Registry::with_limit(layout.root(), resolute::daemon::perm::Broker::new(), 1).following_lifecycle(lifecycle.clone());
    if kind == "refused" { assert!(lifecycle.advance(resolute::daemon::state::LifecycleState::Draining).is_some(), "the daemon could not be put into shutdown"); }
    let outcome = resolute::daemon::automate::fire(&store, &registry, project.to_str().expect("project path"), &automation, 1_800_000_000, true, None).expect("recorded run");
    let fired = match &outcome {
        resolute::daemon::automate::Outcome::Fired { session, .. } => Some(session.clone()),
        resolute::daemon::automate::Outcome::Refused { .. } => None,
        other => panic!("unexpected automation outcome: {other:?}"),
    };
    let run = store.runs(Some(id), 1).map(|runs| runs.into_iter().next()).expect("run lookup").expect("run");
    let path = if fired.is_some() { store.get(id).expect("source retained"); reads::absent_or_list(&store.results_dir()).into_iter().flat_map(|entry| reads::absent_or_list(&entry.path())).map(|entry| entry.path()).next().expect("audit copy") } else { std::path::PathBuf::from(&run.result_path) };
    if let Some(session) = fired.as_ref() { registry.end(session).expect("close owned session"); }
    assert_eq!(fired.is_some(), kind == "fired", "wrong branch was driven: {outcome:?}");
    let body = reads::must_read(&path);
    println!("AUDIT {kind}\n{body}");
    assert!(!body.contains(SECRET), "audit body bypassed the project's configured redactor");
    assert!(!path.to_string_lossy().contains(SECRET), "audit filename exposed the credential");
    assert_eq!(store.get(id).expect("faithful instructions").instructions, automation.instructions);
}

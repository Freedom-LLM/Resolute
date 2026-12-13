mod common;
#[path = "common/mcp.rs"]
mod mcp;

use common::Fixture;
use resolute::daemon::protocol::{Asked, ClientMessage, ServerMessage};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Rig {
    _daemon: common::processes::Owned,
    owner: mcp::Client,
    client: mcp::Client,
    fixture: Fixture,
    _provider: common::FakeProvider,
    layout: resolute::storage::Layout,
    own: PathBuf,
    other: PathBuf,
    own_id: String,
    other_id: String,
}

fn secret(output: &str) -> &str {
    output.lines().map(str::trim).find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit())).unwrap()
}

fn native(client: &mut mcp::Client, session: &str, tool: &str, arguments: Value) -> Value {
    client.call("tool.call", json!({"session_id":session,"tool":tool,"arguments":arguments}))
}

fn before_reply(client: &mut mcp::Client) -> Vec<Value> {
    let id = client.send("session.list", json!({}));
    let mut frames = Vec::new();
    loop {
        let frame = client.next_frame();
        if frame["id"].as_u64() == Some(id) { return frames; }
        frames.push(frame);
    }
}

impl Rig {
    fn new(tag: &str) -> Self {
        let fixture = Fixture::new(tag);
        let provider = common::FakeProvider::start(vec![common::Reply::text("Ready.")]);
        fixture.write_config(&format!("[model]\nbackend = 'custom'\nid = 'test/model'\nbase_url = '{}'\napi_key = 'fixture-token'\n[mcp_server]\nenabled = true\n[dashboard]\nenabled = false\n", provider.base_url()));
        let own = std::fs::canonicalize(fixture.project()).unwrap();
        let other = fixture.root.join("other-project");
        std::fs::create_dir_all(&other).unwrap();
        let other = std::fs::canonicalize(other).unwrap();
        fixture.made_a_project(&own);
        fixture.made_a_project(&other);
        let layout = resolute::storage::Layout::at(fixture.home());
        for (project, marker, file) in [(&own, "amber-project-marker", "amber-note.txt"), (&other, "cobalt-project-marker", "cobalt-note.txt")] {
            resolute::memory::tool::run(&layout, project.to_str().unwrap(), "fixture", None, json!({"action":"write","topic":"notes","description":marker,"content":marker}).as_object().unwrap()).unwrap();
            std::fs::write(project.join(file), marker).unwrap();
        }
        let issued = fixture.cli_at_terminal(&["mcp", "server", "token", "generate"]);
        assert!(issued.ok, "{}", issued.all());
        let owner_token = secret(&issued.stdout).to_string();
        let issued = fixture.cli_at_terminal(&["mcp", "server", "token", "generate", "--trust", "limited", "--tools", "memory,Glob", "--projects", own.to_str().unwrap()]);
        assert!(issued.ok, "{}", issued.all());
        let token = secret(&issued.stdout).to_string();
        let daemon = fixture.start_daemon();
        let mut owner = mcp::Client::connect_waiting(&fixture.home().join("mcp.sock"), Duration::from_secs(30)).paced(mcp::UNDER_THE_RATE_LIMIT);
        assert!(owner.authenticate(&owner_token, "owner").get("error").is_none());
        let own_started = owner.call("session.start", json!({"project_path":own}));
        let other_started = owner.call("session.start", json!({"project_path":other}));
        let own_id = own_started["result"]["session_id"].as_str().unwrap_or_else(|| panic!("{own_started}")).to_string();
        let other_id = other_started["result"]["session_id"].as_str().unwrap_or_else(|| panic!("{other_started}")).to_string();
        let mut client = mcp::Client::connect_waiting(&fixture.home().join("mcp.sock"), Duration::from_secs(30)).paced(mcp::UNDER_THE_RATE_LIMIT);
        assert!(client.authenticate(&token, "project-reader").get("error").is_none());
        Self { _daemon:daemon, owner, client, fixture, _provider:provider, layout, own, other, own_id, other_id }
    }

    fn other_token(&self) -> String {
        let issued = self.fixture.cli_at_terminal(&["mcp", "server", "token", "generate", "--trust", "limited", "--tools", "memory,Glob", "--projects", self.other.to_str().unwrap()]);
        assert!(issued.ok, "{}", issued.all());
        secret(&issued.stdout).to_string()
    }

    fn seed_agent_memory(&self) {
        let dir = resolute::agents::Partitions::agent_dir(&self.layout, "scout");
        std::fs::create_dir_all(&dir).unwrap();
        let topic = resolute::memory::TopicFile::create("shared", "violet-agent-marker", "violet-agent-marker", &resolute::events::clock::now_iso8601(), "fixture");
        std::fs::write(dir.join("shared.md"), topic.render()).unwrap();
        std::fs::write(dir.join("MEMORY.md"), "# Agent Memory\n- [shared](shared.md): violet-agent-marker\n").unwrap();
    }

    fn finish(&mut self, id: &str) {
        let stopped = self.owner.call("session.stop", json!({"session_id":id}));
        assert!(stopped.get("error").is_none(), "{stopped}");
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            let status = self.owner.call("session.status", json!({"session_id":id}));
            if status["result"]["worker_running"] == false || status["error"]["message"].as_str().is_some_and(|message| message.contains("has ended")) { break; }
            assert!(Instant::now() < until, "session never finished: {status}");
        }
        assert!(resolute::session::Meta::read(&self.layout, id).unwrap().state.is_terminal());
    }
}

#[test]
fn a_limited_native_call_cannot_choose_an_agent_memory_partition() {
    let mut rig = Rig::new("limited-agent-partition");
    rig.seed_agent_memory();
    let control = native(&mut rig.owner, &rig.own_id, "memory", json!({"action":"list","partition":"agent:scout"}));
    assert!(control.to_string().contains("violet-agent-marker"), "{control}");
    let refused = native(&mut rig.client, &rig.own_id, "memory", json!({"action":"list","partition":"agent:scout"}));
    assert_eq!(refused["error"]["code"], -32003, "a limited token read global agent memory: {refused}");
    assert!(refused["error"]["message"].as_str().unwrap().contains("Manual: MCP"));
    let own = native(&mut rig.client, &rig.own_id, "memory", json!({"action":"list","partition":"project"}));
    assert!(own.to_string().contains("amber-project-marker"), "{own}");
}

#[test]
fn an_agent_session_does_not_add_its_own_memory_to_a_limited_project_read() {
    let mut rig = Rig::new("limited-agent-default");
    let package = rig.fixture.root.join("agent-package");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("resolute.toml"), format!("[agent]\nname = 'scout'\nversion = '1.0.0'\nsummary = 'Source reader'\nlicense = 'AGPL-3.0'\n[identity]\nrole = 'reader'\npersona = 'Read the assigned project.'\n[runtime]\nmodel = 'test/model'\n[memory]\nscope = 'agent'\n[schedule]\ntype = 'event-driven'\n[access]\nprojects = ['{}']\n", rig.own.display())).unwrap();
    let installed = rig.fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "{}", installed.all());
    let activated = rig.fixture.cli(&["agent", "activate", "scout"]);
    assert!(activated.ok, "{}", activated.all());
    rig.seed_agent_memory();
    let wire = resolute::cli::client::Client::connect(&rig.fixture.home().join("resolute.sock")).unwrap();
    let started = wire.request(&ClientMessage::SessionStart { project_path:rig.own.display().to_string(), model:"test/model".into(), detach:true, task:None, asked:Asked { agent:Some("scout".into()), ..Default::default() }, resume:None }, |frame| match frame { ServerMessage::Reply { data } => Some(Ok(data.clone())), ServerMessage::Error { message } => Some(Err(message.clone())), _ => None }).unwrap();
    let id = started["session_id"].as_str().unwrap();
    let control = native(&mut rig.owner, id, "memory", json!({"action":"list"}));
    assert!(control.to_string().contains("violet-agent-marker"), "the agent control did not read its own memory: {control}");
    let project = native(&mut rig.client, id, "memory", json!({"action":"list"}));
    assert!(project.to_string().contains("amber-project-marker"), "{project}");
    assert!(!project.to_string().contains("violet-agent-marker"), "an implicit agent partition crossed a project grant: {project}");
}

fn replay_finished(tool: &str) {
    let mut rig = Rig::new(&format!("limited-finished-replay-{tool}"));
    let arguments = if tool == "memory" { json!({"action":"list"}) } else { json!({"pattern":"*.txt"}) };
    let own = native(&mut rig.owner, &rig.own_id, tool, arguments.clone());
    let other = native(&mut rig.owner, &rig.other_id, tool, arguments);
    assert!(own.to_string().contains("amber"), "{own}");
    assert!(other.to_string().contains("cobalt"), "{other}");
    let own_id = rig.own_id.clone(); let other_id = rig.other_id.clone();
    rig.finish(&own_id); rig.finish(&other_id);
    let own = rig.client.call("events.replay", json!({"session_id":own_id}));
    assert!(own.to_string().contains("amber"), "the allowed finished session was hidden: {own}");
    let other = rig.client.call("events.replay", json!({"session_id":other_id}));
    assert_eq!(other["error"]["code"], -32003, "a finished foreign session disclosed {tool} events: {other}");
}

#[test]
fn a_limited_replay_cannot_read_finished_foreign_memory_events() { replay_finished("memory"); }

#[test]
fn a_limited_replay_cannot_read_finished_foreign_events_of_other_tools() { replay_finished("Glob"); }

#[test]
fn a_limited_session_list_contains_only_granted_projects() {
    let mut rig = Rig::new("limited-session-project-list");
    let listed = rig.client.call("session.list", json!({}));
    assert!(listed.to_string().contains(&rig.own_id), "the allowed session is missing: {listed}");
    assert!(!listed.to_string().contains(&rig.other_id), "a foreign session was listed: {listed}");
}

#[test]
fn an_existing_subscription_checks_the_current_token_projects_on_every_event() {
    let mut rig = Rig::new("limited-live-project-events");
    let subscribed = rig.client.call("events.subscribe", json!({"session_id":rig.own_id}));
    assert_eq!(subscribed["result"]["subscribed"], true, "{subscribed}");
    before_reply(&mut rig.client);
    let own = native(&mut rig.owner, &rig.own_id, "Glob", json!({"pattern":"*.txt"}));
    assert!(own.to_string().contains("amber-note.txt"), "{own}");
    let frames = before_reply(&mut rig.client);
    assert!(frames.iter().any(|frame| frame.to_string().contains("amber-note.txt")), "own live events did not arrive: {frames:?}");
    let token = rig.other_token();
    assert!(rig.client.authenticate(&token, "project-reader").get("error").is_none());
    let own = native(&mut rig.owner, &rig.own_id, "Glob", json!({"pattern":"*.txt"}));
    assert!(own.to_string().contains("amber-note.txt"), "{own}");
    let frames = before_reply(&mut rig.client);
    assert!(!frames.iter().any(|frame| frame["method"] == "events.event"), "an old subscription leaked events outside the new token's projects: {frames:?}");
    let refused = rig.client.call("events.subscribe", json!({"session_id":rig.own_id}));
    assert_eq!(refused["error"]["code"], -32003, "the cached subscription bypassed a changed grant: {refused}");
    let subscribed = rig.client.call("events.subscribe", json!({"session_id":rig.other_id}));
    assert_eq!(subscribed["result"]["subscribed"], true, "{subscribed}");
    before_reply(&mut rig.client);
    native(&mut rig.owner, &rig.other_id, "Glob", json!({"pattern":"*.txt"}));
    let frames = before_reply(&mut rig.client);
    assert!(frames.iter().any(|frame| frame.to_string().contains("cobalt-note.txt")), "the newly granted project's events did not arrive: {frames:?}");
}

#[test]
fn a_redirected_project_cannot_read_memory_under_its_old_path_key() {
    let mut rig = Rig::new("limited-canonical-memory-key");
    let token = rig.other_token();
    assert!(rig.client.authenticate(&token, "project-reader").get("error").is_none());
    std::fs::rename(&rig.own, rig.fixture.root.join("moved-project")).unwrap();
    std::os::unix::fs::symlink(&rig.other, &rig.own).unwrap();
    let refused = native(&mut rig.client, &rig.own_id, "memory", json!({"action":"list"}));
    assert_eq!(refused["error"]["code"], -32003, "the check followed the new project but the read disclosed its old memory key: {refused}");
    let fresh = rig.owner.call("session.start", json!({"project_path":rig.own}));
    let id = fresh["result"]["session_id"].as_str().unwrap();
    let project = native(&mut rig.client, id, "memory", json!({"action":"list"}));
    assert!(project.to_string().contains("cobalt-project-marker"), "the canonical project control failed: {project}");
    assert!(!project.to_string().contains("amber-project-marker"));
    let replay = rig.client.call("events.replay", json!({"session_id":rig.own_id}));
    assert_eq!(replay["error"]["code"], -32003, "redirecting a directory retagged its old event history: {replay}");
}

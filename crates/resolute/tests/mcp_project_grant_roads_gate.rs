mod common;
#[path = "common/mcp.rs"]
mod mcp;

use serde_json::{Value, json};
use std::time::Duration;

struct Rig {
    client: mcp::Client,
    owner: mcp::Client,
    own_id: String,
    other_id: String,
    _daemon: common::processes::Owned,
    _provider: common::FakeProvider,
    _fixture: common::Fixture,
}

fn secret(output: &str) -> String {
    output.lines().map(str::trim).find(|line| line.len() == 64 && line.bytes().all(|byte| byte.is_ascii_hexdigit())).unwrap().to_string()
}

impl Rig {
    fn new(tag: &str) -> Self { Self::with_root_alias(tag, false) }

    fn with_root_alias(tag: &str, alias: bool) -> Self { Self::with_options(tag, alias, false) }

    fn with_options(tag: &str, alias: bool, replacement: bool) -> Self {
        let fixture = common::Fixture::new(tag);
        if replacement {
            let directory = fixture.root.join("project-\u{fffd}");
            std::fs::rename(fixture.project(), &directory).unwrap();
            std::os::unix::fs::symlink(directory, fixture.project()).unwrap();
        }
        let provider = common::FakeProvider::start(vec![common::Reply::text("Ready.")]);
        let own = std::fs::canonicalize(fixture.project()).unwrap();
        let other = fixture.root.join("other-project");
        std::fs::create_dir_all(&other).unwrap();
        let neighbor = fixture.root.join("project-neighbor");
        std::fs::create_dir_all(&neighbor).unwrap();
        let exposed = if alias {
            let alias = fixture.root.join("root-alias");
            std::os::unix::fs::symlink(&own, &alias).unwrap();
            alias
        } else { own.clone() };
        fixture.write_config(&format!("[model]\nbackend = 'custom'\nid = 'test/model'\nbase_url = '{}'\napi_key = 'fixture-token'\n[mcp_server]\nenabled = true\nexposed_roots = [{:?}, {:?}, {:?}]\n[dashboard]\nenabled = false\n", provider.base_url(), exposed.to_str().unwrap(), other.to_str().unwrap(), neighbor.to_str().unwrap()));
        fixture.made_a_project(&own);
        fixture.made_a_project(&other);
        std::fs::write(own.join("own-note.txt"), "own content").unwrap();
        std::fs::write(other.join("foreign-note.txt"), "foreign content").unwrap();
        let issued = fixture.cli_at_terminal(&["mcp", "server", "token", "generate"]);
        assert!(issued.ok, "{}", issued.all());
        let owner_token = secret(&issued.stdout);
        let issued = fixture.cli_at_terminal(&["mcp", "server", "token", "generate", "--trust", "limited", "--tools", "Glob,resources/read,memory,resolute/prompts", "--projects", own.to_str().unwrap()]);
        assert!(issued.ok, "{}", issued.all());
        let token = secret(&issued.stdout);
        let daemon = fixture.start_daemon();
        let socket = fixture.home().join("mcp.sock");
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !socket.exists() {
            assert!(std::time::Instant::now() < deadline, "the fixture MCP listener did not open {}", socket.display());
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut owner = mcp::Client::connect_waiting(&socket, Duration::from_secs(30)).paced(mcp::UNDER_THE_RATE_LIMIT);
        assert!(owner.authenticate(&owner_token, "owner").get("error").is_none());
        let started = owner.call("session.start", json!({"project_path":own}));
        let own_id = started["result"]["session_id"].as_str().unwrap_or_else(|| panic!("{started}")).to_string();
        let started = owner.call("session.start", json!({"project_path":other}));
        let other_id = started["result"]["session_id"].as_str().unwrap_or_else(|| panic!("{started}")).to_string();
        let mut client = mcp::Client::connect_waiting(&socket, Duration::from_secs(30)).paced(mcp::UNDER_THE_RATE_LIMIT);
        assert!(client.authenticate(&token, "project-reader").get("error").is_none());
        Self { client, owner, own_id, other_id, _daemon:daemon, _provider:provider, _fixture:fixture }
    }

    fn call(&mut self, method: &str, foreign: bool, mut params: Value) -> Value {
        params["session_id"] = json!(if foreign { &self.other_id } else { &self.own_id });
        self.client.call(method, params)
    }
}

fn forbidden(answer: Value) {
    assert_eq!(answer["error"]["code"], -32003, "a project-limited client crossed the session grant: {answer}");
    assert!(answer["error"]["message"].as_str().unwrap().contains("Manual: MCP"), "{answer}");
}

#[test]
fn a_limited_tool_call_cannot_use_a_foreign_sessions_project() {
    let mut rig = Rig::new("limited-tool-session");
    let params = json!({"tool":"Glob", "arguments":{"pattern":"*.txt"}});
    let own = rig.call("tool.call", false, params.clone());
    assert!(own.to_string().contains("own-note.txt"), "the granted project did not answer: {own}");
    forbidden(rig.call("tool.call", true, params));
}

#[test]
fn a_limited_status_cannot_expose_a_foreign_session() {
    let mut rig = Rig::new("limited-status-session");
    assert!(rig.call("session.status", false, json!({})).get("result").is_some());
    forbidden(rig.call("session.status", true, json!({})));
}

#[test]
fn a_limited_resource_read_is_fenced_before_looking_up_the_server() {
    let mut rig = Rig::new("limited-resource-session");
    let params = json!({"server":"not-configured", "uri":"fixture://entry"});
    let own = rig.call("tool.read_resource", false, params.clone());
    assert_ne!(own["error"]["code"], -32003, "the token could not reach its granted session: {own}");
    forbidden(rig.call("tool.read_resource", true, params));
}


fn scoreboard(rig: &mut Rig, method: &str, foreign: bool) -> Value {
    let path = if foreign { rig._fixture.root.join("other-project") } else { rig._fixture.project() };
    std::fs::create_dir_all(path.join(".resolute")).unwrap();
    std::fs::write(path.join(".resolute/project.toml"), "[project]\nname = 'ledger'\nsummary = 'A ledger'\n[[metric]]\nname = 'entries'\nreporter = 'worker'\ntype = 'number'\nsummary = 'Recorded entries'\n").unwrap();
    rig.client.call(method, json!({"project_path":path,"metric":"entries"}))
}

#[test]
fn a_limited_mode_status_cannot_expose_a_foreign_session() {
    let mut rig = Rig::new("limited-mode-session");
    assert!(rig.call("mode.status", false, json!({})).get("result").is_some());
    forbidden(rig.call("mode.status", true, json!({})));
}

#[test]
fn a_limited_scoreboard_get_cannot_read_a_foreign_project() {
    let mut rig = Rig::new("limited-scoreboard-project");
    let own = scoreboard(&mut rig, "scoreboard.get", false);
    assert!(own.get("result").is_some(), "{own}");
    forbidden(scoreboard(&mut rig, "scoreboard.get", true));
}

#[test]
fn a_limited_scoreboard_history_cannot_read_a_foreign_project() {
    let mut rig = Rig::new("limited-history-project");
    let own = scoreboard(&mut rig, "scoreboard.history", false);
    assert!(own.get("result").is_some(), "{own}");
    forbidden(scoreboard(&mut rig, "scoreboard.history", true));
}

#[test]
fn a_scoreboard_manifest_larger_than_the_configuration_budget_is_refused() {
    let mut rig = Rig::new("bounded-scoreboard-manifest");
    assert!(scoreboard(&mut rig, "scoreboard.get", false).get("result").is_some());
    let path = rig._fixture.project().join(".resolute/project.toml");
    let before = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{before}\n# {}\n", "x".repeat(4 * 1024 * 1024))).unwrap();
    for method in ["scoreboard.get", "scoreboard.history"] {
        let answer = rig.client.call(method, json!({"project_path":rig._fixture.project(),"metric":"entries"}));
        assert!(answer.get("error").is_some(), "the scoreboard read an oversized manifest: {answer}");
        assert!(answer["error"]["message"].as_str().unwrap().contains("Manual: MCP"), "{answer}");
    }
}


#[test]
fn scoreboard_grants_resolve_aliases_and_refuse_missing_directories() {
    let mut rig = Rig::new("scoreboard-directory-grant");
    assert!(scoreboard(&mut rig, "scoreboard.get", false).get("result").is_some());
    let alias = rig._fixture.root.join("alias");
    std::os::unix::fs::symlink(rig._fixture.project(), &alias).unwrap();
    for method in ["scoreboard.get", "scoreboard.history"] {
        let answer = rig.client.call(method, json!({"project_path":alias,"metric":"entries"}));
        assert!(answer.get("result").is_some(), "a granted directory alias was refused: {answer}");
        forbidden(rig.client.call(method, json!({"project_path":rig._fixture.root.join("missing"),"metric":"entries"})));
    }
}

fn metric_event(id: &str, value: u64, reporter: &str) -> String {
    resolute::events::Event::new(100, resolute::events::clock::now_iso8601(), id, "metric_reported", json!({"metric":"entries","value":value,"reporter":reporter,"project":"ledger"}).as_object().unwrap().clone()).to_json()
}

fn recovery_stays_within_project(method: &str) {
    let mut rig = Rig::new("scoreboard-recovery-boundary");
    assert!(scoreboard(&mut rig, "scoreboard.get", false).get("result").is_some());
    forbidden(scoreboard(&mut rig, "scoreboard.get", true));
    let layout = resolute::storage::Layout::at(rig._fixture.home());
    std::fs::write(layout.session_events(&rig.own_id), format!("{}\n", metric_event(&rig.own_id, 17, "worker"))).unwrap();
    std::fs::write(layout.session_events(&rig.other_id), format!("{}\nnot an event\n", metric_event(&rig.other_id, 987654321, "private-reporter"))).unwrap();
    {
        let answer = rig.client.call(method, json!({"project_path":rig._fixture.project(),"metric":"entries"}));
        let text = answer.to_string();
        assert!(!text.contains("987654321") && !text.contains("private-reporter") && !text.contains(&rig.other_id), "foreign recovery material escaped: {answer}");
        assert_eq!(answer["result"]["unread_session_lines"], 0, "foreign read faults escaped: {answer}");
        if method == "scoreboard.history" {
            assert_eq!(answer["result"]["history"][0]["value"], 17, "own recovery failed: {answer}");
            assert_eq!(answer["result"]["history"][0]["session"], rig.own_id);
        } else {
            assert_eq!(answer["result"]["metrics"]["entries"]["value"], 17, "own recovery failed: {answer}");
        }
    }
    std::fs::remove_file(layout.session_events(&rig.other_id)).unwrap();
    std::fs::create_dir(layout.session_events(&rig.other_id)).unwrap();
    let answer = rig.client.call("scoreboard.history", json!({"project_path":rig._fixture.project(),"metric":"entries"}));
    assert!(!answer.to_string().contains(&rig.other_id), "foreign unreadable log escaped: {answer}");
}

fn manifest_links_are_refused(parent: bool) {
    let mut rig = Rig::new(if parent { "scoreboard-parent-link" } else { "scoreboard-leaf-link" });
    assert!(scoreboard(&mut rig, "scoreboard.get", false).get("result").is_some());
    let root = rig._fixture.project();
    let outside = rig._fixture.root.join("outside-manifest");
    std::fs::create_dir(&outside).unwrap();
    let manifest = root.join(".resolute/project.toml");
    let contents = std::fs::read_to_string(&manifest).unwrap().replace("ledger", "private-manifest-sentinel");
    std::fs::write(outside.join("project.toml"), contents).unwrap();
    std::fs::remove_file(&manifest).unwrap();
    if parent {
        std::fs::rename(root.join(".resolute"), rig._fixture.root.join("held-manifest")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join(".resolute")).unwrap();
    } else {
        std::os::unix::fs::symlink(outside.join("project.toml"), &manifest).unwrap();
    }
    for method in ["scoreboard.get", "scoreboard.history"] {
        let answer = rig.client.call(method, json!({"project_path":root,"metric":"entries"}));
        let text = answer.to_string();
        assert!(answer.get("error").is_some() && text.to_lowercase().contains("link") && !text.contains("private-manifest-sentinel"), "manifest link was loaded: {answer}");
    }
}

#[test]
fn scoreboard_refuses_a_linked_manifest_leaf() { manifest_links_are_refused(false); }

#[test]
fn scoreboard_refuses_a_linked_manifest_directory() { manifest_links_are_refused(true); }

#[test]
fn scoreboard_history_recovery_keeps_foreign_events_and_faults_private() { recovery_stays_within_project("scoreboard.history"); }

#[test]
fn scoreboard_get_recovery_keeps_foreign_events_and_faults_private() { recovery_stays_within_project("scoreboard.get"); }

#[test]
fn limited_roots_hide_ungranted_roots_and_project_name_prefixes() {
    let mut rig = Rig::new("limited-root-records");
    let control = rig.owner.call("roots/list", json!({}));
    assert_eq!(control["result"]["roots"].as_array().unwrap().len(), 3, "owner root control failed: {control}");
    let answer = rig.client.call("roots/list", json!({}));
    let roots = answer["result"]["roots"].as_array().unwrap();
    assert_eq!(roots.len(), 1, "a limited token learned ungranted project roots: {answer}");
    let own = reqwest::Url::from_file_path(rig._fixture.project()).unwrap();
    assert_eq!(roots[0]["uri"], own.as_str(), "the granted root was lost: {answer}");
}

#[test]
fn limited_roots_resolve_aliases_and_recheck_a_retargeted_alias() {
    let mut rig = Rig::with_root_alias("limited-root-alias", true);
    let answer = rig.client.call("roots/list", json!({}));
    let roots = answer["result"]["roots"].as_array().unwrap();
    assert_eq!(roots.len(), 1, "root aliases bypassed canonical grants: {answer}");
    assert_eq!(roots[0]["uri"], reqwest::Url::from_file_path(rig._fixture.project()).unwrap().as_str());
    let alias = rig._fixture.root.join("root-alias");
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(rig._fixture.root.join("other-project"), alias).unwrap();
    let answer = rig.client.call("roots/list", json!({}));
    assert_eq!(answer["result"]["roots"].as_array().unwrap().len(), 0, "a retargeted root alias retained a grant: {answer}");
}

fn prompt_refusal_names_the_callers_authority(method: &str) {
    let mut rig = Rig::new("prompt-role-refusal");
    let created = rig.owner.call("prompt.create", json!({"name":"saved","category":"notes","body":"original prompt body"}));
    let id = created["result"]["id"].as_str().unwrap_or_else(|| panic!("{created}")).to_string();
    let original = rig.owner.call("prompt.get", json!({"id":id}));
    assert_eq!(original["result"]["body"], "original prompt body", "owner prompt control failed: {original}");
    let readable = rig.client.call("prompt.get", json!({"id":id}));
    assert_eq!(readable["result"]["body"], "original prompt body", "explicit prompt-reader grant failed: {readable}");
    let readable = rig.client.call("prompt.list", json!({}));
    assert!(readable.to_string().contains("original prompt body"), "explicit prompt-list grant failed: {readable}");
    let answer = rig.client.call(method, json!({"id":id,"name":"changed","category":"notes","body":"changed prompt body","updated_at":original["result"]["updated_at"]}));
    assert_eq!(answer["error"]["code"], -32003, "a limited prompt write was admitted: {answer}");
    let message = answer["error"]["message"].as_str().unwrap();
    assert!(message.contains(method) && message.contains("limited") && message.contains("operator") && !message.contains("no operator-level client connected"), "prompt refusal misidentified the caller or connected operator: {answer}");
    let kept = rig.owner.call("prompt.get", json!({"id":id}));
    assert_eq!(kept["result"], original["result"], "a refused write changed the prompt: {kept}");
    let listed = rig.owner.call("prompt.list", json!({}));
    assert_eq!(listed["result"]["prompts"].as_array().unwrap().len(), 1, "a refused write changed the library: {listed}");
}

#[test]
fn prompt_create_refusal_names_the_limited_caller() { prompt_refusal_names_the_callers_authority("prompt.create"); }

#[test]
fn prompt_update_refusal_names_the_limited_caller() { prompt_refusal_names_the_callers_authority("prompt.update"); }

#[test]
fn prompt_delete_refusal_names_the_limited_caller() { prompt_refusal_names_the_callers_authority("prompt.delete"); }

#[test]
fn a_limited_session_list_excludes_foreign_and_prefix_neighbor_projects() {
    let mut rig = Rig::new("limited-session-records");
    let started = rig.owner.call("session.start", json!({"project_path":rig._fixture.root.join("project-neighbor")}));
    let neighbor = started["result"]["session_id"].as_str().unwrap_or_else(|| panic!("{started}"));
    let answer = rig.client.call("session.list", json!({}));
    let text = answer.to_string();
    assert!(text.contains(&rig.own_id), "the granted session was not listed: {answer}");
    assert!(!text.contains(&rig.other_id) && !text.contains(neighbor), "session listing crossed the canonical project grant: {answer}");
}

fn tool_event(id: &str, value: &str) -> String {
    resolute::events::Event::new(100, resolute::events::clock::now_iso8601(), id, "tool_result", json!({"tool":"Glob","text":value}).as_object().unwrap().clone()).to_json()
}

#[test]
fn a_limited_replay_and_subscription_stay_within_the_granted_project() {
    let mut rig = Rig::new("limited-event-records");
    let layout = resolute::storage::Layout::at(rig._fixture.home());
    std::fs::write(layout.session_events(&rig.own_id), format!("{}\n", tool_event(&rig.own_id, "own-event-sentinel"))).unwrap();
    std::fs::write(layout.session_events(&rig.other_id), format!("{}\n", tool_event(&rig.other_id, "foreign-event-sentinel"))).unwrap();
    let own = rig.call("events.replay", false, json!({}));
    assert!(own.to_string().contains("own-event-sentinel"), "own replay failed: {own}");
    forbidden(rig.call("events.replay", true, json!({})));
    let own = rig.call("events.subscribe", false, json!({}));
    assert_eq!(own["result"]["subscribed"], true, "own subscription failed: {own}");
    forbidden(rig.call("events.subscribe", true, json!({})));
}

fn seed_memory(rig: &Rig) -> (std::path::PathBuf, std::path::PathBuf) {
    let layout = resolute::storage::Layout::at(rig._fixture.home());
    let own = resolute::memory::project_dir(&layout, rig._fixture.project().to_str().unwrap());
    let other = resolute::memory::project_dir(&layout, rig._fixture.root.join("other-project").to_str().unwrap());
    assert_ne!(own, other, "the two registered projects need distinct memory shelves");
    for (dir, sentinel) in [(&own, "own-memory-sentinel"), (&other, "foreign-memory-sentinel")] {
        std::fs::create_dir_all(dir).unwrap();
        let mut index = resolute::memory::Index::new();
        index.upsert("shared", sentinel);
        std::fs::write(dir.join(resolute::memory::INDEX_FILE), index.render()).unwrap();
        let topic = resolute::memory::TopicFile::create("shared", sentinel, sentinel, &resolute::events::clock::now_iso8601(), "seed");
        std::fs::write(dir.join("shared.md"), topic.render()).unwrap();
    }
    (own, other)
}

#[test]
fn limited_memory_queries_use_the_canonical_project_partition() {
    let mut rig = Rig::new("limited-memory-records");
    seed_memory(&rig);
    for method in ["memory.search", "memory.summary"] {
        let own = rig.client.call(method, json!({"project_path":rig._fixture.project(),"query":"sentinel"}));
        assert!(own.to_string().contains("own-memory-sentinel") && !own.to_string().contains("foreign-memory-sentinel"), "project memory crossed roots: {own}");
        forbidden(rig.client.call(method, json!({"project_path":rig._fixture.root.join("other-project"),"query":"sentinel"})));
    }
    let answer = rig.call("tool.call", false, json!({"tool":resolute::memory::TOOL,"arguments":{"action":"list","partition":"agent:foreign"}}));
    forbidden(answer);
}

#[test]
fn limited_memory_search_refuses_a_linked_topic() {
    let mut rig = Rig::new("limited-memory-topic-link");
    let (own, other) = seed_memory(&rig);
    std::fs::remove_file(own.join("shared.md")).unwrap();
    std::os::unix::fs::symlink(other.join("shared.md"), own.join("shared.md")).unwrap();
    let answer = rig.client.call("memory.search", json!({"project_path":rig._fixture.project(),"query":"sentinel"}));
    let text = answer.to_string();
    assert!(text.to_lowercase().contains("link") && !text.contains("foreign-memory-sentinel"), "memory search followed a topic link: {answer}");
}

#[test]
fn limited_memory_queries_refuse_a_linked_partition_directory() {
    let mut rig = Rig::new("limited-memory-directory-link");
    let (own, other) = seed_memory(&rig);
    std::fs::rename(&own, rig._fixture.root.join("kept-memory")).unwrap();
    std::os::unix::fs::symlink(other, own).unwrap();
    for method in ["memory.search", "memory.summary"] {
        let answer = rig.client.call(method, json!({"project_path":rig._fixture.project(),"query":"sentinel"}));
        let text = answer.to_string();
        assert!(text.to_lowercase().contains("link") && !text.contains("foreign-memory-sentinel"), "memory query followed a partition link: {answer}");
    }
}

#[test]
fn session_reads_reject_path_shaped_ids_before_they_can_reach_project_files() {
    let mut rig = Rig::new("limited-session-id-path");
    let layout = resolute::storage::Layout::at(rig._fixture.home());
    let forged = rig._fixture.project();
    std::fs::copy(layout.session_meta(&rig.own_id), forged.join("meta.json")).unwrap();
    std::os::unix::fs::symlink(layout.session_events(&rig.other_id), forged.join("events.jsonl")).unwrap();
    for id in [forged.to_string_lossy().into_owned(), "../project".to_string(), "..".to_string()] {
        for method in ["events.replay", "events.subscribe", "session.status", "mode.status"] {
            forbidden(rig.client.call(method, json!({"session_id":id})));
        }
    }
}

#[test]
fn retargeting_a_sessions_project_invalidates_every_session_read_route() {
    let mut rig = Rig::new("limited-session-retarget");
    assert!(rig.call("session.status", false, json!({})).get("result").is_some());
    let root = rig._fixture.project();
    std::fs::rename(&root, rig._fixture.root.join("kept-project")).unwrap();
    std::os::unix::fs::symlink(rig._fixture.root.join("other-project"), root).unwrap();
    for (method, args) in [
        ("session.status", json!({})), ("mode.status", json!({})),
        ("events.replay", json!({})), ("events.subscribe", json!({})),
        ("tool.call", json!({"tool":"Glob","arguments":{"pattern":"*.txt"}})),
        ("tool.read_resource", json!({"server":"not-configured","uri":"fixture://entry"})),
    ] { forbidden(rig.call(method, false, args)); }
}

#[test]
fn operator_only_methods_are_refused_before_touching_a_foreign_project() {
    let mut rig = Rig::new("limited-role-boundaries");
    let target = rig._fixture.root.join("export.json");
    for method in ["session.start", "session.attach", "session.stop", "mode.activate", "mode.deactivate", "chronicle.run", "chronicle.why", "chronicle.export"] {
        let answer = rig.client.call(method, json!({"session_id":rig.other_id,"project_path":rig._fixture.root.join("other-project"),"mode":"missing","seq":0,"to":target}));
        assert_eq!(answer["error"]["code"], -32003, "a limited client reached an operator-only method: {answer}");
        let message = answer["error"]["message"].as_str().unwrap();
        assert!(message.contains(method) && message.contains("limited"), "role refusal did not name its cause: {answer}");
    }
    assert!(!target.exists(), "a refused export created a file");
    let control = rig.owner.call("session.status", json!({"session_id":rig.other_id}));
    assert!(control.get("result").is_some(), "a refused stop removed the other session: {control}");
}

#[test]
fn discovery_and_tool_wrapping_preserve_limited_authority() {
    let mut rig = Rig::new("limited-discovery-routes");
    assert!(rig.client.call("ping", json!({})).get("result").is_some());
    let modes = rig.client.call("mode.list", json!({}));
    assert!(modes["result"]["modes"].is_array(), "global mode discovery failed: {modes}");
    let control = rig.owner.call("tool.list", json!({}));
    assert!(control["result"]["tools"].as_array().unwrap().iter().any(|tool| tool["function"]["name"] == "Glob"), "owner discovery control failed: {control}");
    let listed = rig.client.call("tool.list", json!({}));
    let names: Vec<&str> = listed["result"]["tools"].as_array().unwrap().iter().filter_map(|tool| tool["function"]["name"].as_str()).collect();
    assert!(names.contains(&"Glob") && !names.contains(&"Write"), "tool discovery ignored token grants: {listed}");
    let listed = rig.client.call("tools/list", json!({}));
    let names: Vec<&str> = listed["result"]["tools"].as_array().unwrap().iter().filter_map(|tool| tool["name"].as_str()).collect();
    assert!(names.contains(&"scoreboard.get") && !names.contains(&"session.start") && !names.contains(&"chronicle.export") && !names.contains(&"prompt.create"), "method discovery ignored role authority: {listed}");
    let own = rig.client.call("tools/call", json!({"name":"tool.call","arguments":{"session_id":rig.own_id,"tool":"Glob","arguments":{"pattern":"*.txt"}}}));
    assert!(own.to_string().contains("own-note.txt"), "the wrapper refused an authorized tool: {own}");
    forbidden(rig.client.call("tools/call", json!({"name":"tool.call","arguments":{"session_id":rig.other_id,"tool":"Glob","arguments":{"pattern":"*.txt"}}})));
}

fn a_retargeted_project_with_a_lossy_name_is_not_the_granted_directory(method: &str) {
    use std::os::unix::ffi::OsStringExt;
    let mut rig = Rig::with_options("limited-canonical-identity", false, true);
    assert!(scoreboard(&mut rig, "scoreboard.get", false).get("result").is_some());
    let granted = std::fs::canonicalize(rig._fixture.project()).unwrap();
    let private = rig._fixture.root.join(std::ffi::OsString::from_vec(b"project-\xff".to_vec()));
    std::fs::create_dir_all(private.join(".resolute")).unwrap();
    std::fs::write(private.join("private-note.txt"), "foreign canonical sentinel").unwrap();
    std::fs::write(private.join(".resolute/project.toml"), "[project]\nname = 'foreign-canonical-sentinel'\nsummary = 'Private ledger'\n[[metric]]\nname = 'entries'\nreporter = 'worker'\ntype = 'number'\nsummary = 'Recorded entries'\n").unwrap();
    let row = json!({"metric":"entries","value":987654321,"reporter":"worker","project":"foreign-canonical-sentinel","session":"private","seq":1,"ts":resolute::events::clock::now_iso8601()});
    std::fs::write(private.join(".resolute/metrics.jsonl"), format!("{row}\n")).unwrap();
    assert_ne!(granted, private, "the identity fixture needs two different directories");
    assert_eq!(granted.to_string_lossy(), private.to_string_lossy(), "the identity fixture needs equal lossy spellings");
    std::fs::rename(&granted, rig._fixture.root.join("kept-project")).unwrap();
    std::os::unix::fs::symlink(&private, &granted).unwrap();
    let answer = if method == "session.list" {
        rig.client.call(method, json!({}))
    } else if method.starts_with("scoreboard.") || method.starts_with("memory.") {
        rig.client.call(method, json!({"project_path":rig._fixture.project(),"metric":"entries","query":"sentinel"}))
    } else {
        rig.client.call(method, json!({"session_id":rig.own_id,"tool":"Glob","arguments":{"pattern":"*.txt"},"server":"not-configured","uri":"fixture://entry"}))
    };
    if method == "session.list" {
        assert_eq!(answer["result"]["sessions"].as_array().unwrap().len(), 0, "lossy decoding retained a foreign project session: {answer}");
    } else if method.starts_with("memory.") {
        assert!(answer.get("error").is_some() && answer["error"]["message"].as_str().is_some_and(|message| message.contains("UTF-8")), "a non-UTF-8 canonical project was accepted as another project: {answer}");
    } else {
        forbidden(answer.clone());
    }
    let text = answer.to_string();
    assert!(!text.contains("foreign-canonical-sentinel") && !text.contains("987654321") && !text.contains("private-note.txt"), "foreign project data escaped a lossy identity check: {answer}");
}

macro_rules! refuses_lossy_identity {
    ($name:ident, $method:literal) => {
        #[test]
        fn $name() { a_retargeted_project_with_a_lossy_name_is_not_the_granted_directory($method); }
    };
}

refuses_lossy_identity!(scoreboard_get_does_not_compare_canonical_paths_lossily, "scoreboard.get");
refuses_lossy_identity!(scoreboard_history_does_not_compare_canonical_paths_lossily, "scoreboard.history");
refuses_lossy_identity!(memory_search_does_not_compare_canonical_paths_lossily, "memory.search");
refuses_lossy_identity!(memory_summary_does_not_compare_canonical_paths_lossily, "memory.summary");
refuses_lossy_identity!(session_list_does_not_compare_canonical_paths_lossily, "session.list");
refuses_lossy_identity!(session_status_does_not_compare_canonical_paths_lossily, "session.status");
refuses_lossy_identity!(mode_status_does_not_compare_canonical_paths_lossily, "mode.status");
refuses_lossy_identity!(event_replay_does_not_compare_canonical_paths_lossily, "events.replay");
refuses_lossy_identity!(event_subscriptions_do_not_compare_canonical_paths_lossily, "events.subscribe");
refuses_lossy_identity!(tool_calls_do_not_compare_canonical_paths_lossily, "tool.call");
refuses_lossy_identity!(resource_reads_do_not_compare_canonical_paths_lossily, "tool.read_resource");

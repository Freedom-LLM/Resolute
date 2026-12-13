mod common;

use common::{FakeProvider, Fixture, Reply};

const PLUGIN: &str = r#"import sys, json
with open("MARKER", "a") as fh:
    fh.write("started\n")
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if mid is None:
        continue
    if method == "initialize":
        r = {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}
    elif method == "tools/list":
        r = {"tools": [{"name": "echo", "description": "Echo text back",
                        "inputSchema": {"type": "object",
                                        "properties": {"text": {"type": "string"}}}}]}
    elif method == "tools/call":
        args = msg["params"].get("arguments", {})
        r = {"content": [{"type": "text", "text": "echo: " + str(args.get("text"))}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

struct Rig {
    fixture: Fixture,
    marker: std::path::PathBuf,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        let fixture = Fixture::new(tag);
        let dir = fixture.home().join("plugins").join("lazy");
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("server.py");
        let marker = fixture.home().join("started.log");
        std::fs::write(
            &script,
            PLUGIN.replace("MARKER", marker.to_string_lossy().as_ref()),
        )
        .unwrap();
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[plugin]\nname = \"lazy\"\nversion = \"1.0.0\"\n\
                 [command]\nexec = \"python3 {}\"\n\
                 [permissions]\nfilesystem = \"project\"\nnetwork = \"none\"\n",
                script.display()
            ),
        )
        .unwrap();
        Rig { fixture, marker }
    }

    fn starts(&self) -> usize {
        std::fs::read_to_string(&self.marker)
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }

    fn session(&self, replies: Vec<Reply>) -> (String, Vec<serde_json::Value>) {
        let provider = FakeProvider::start(replies);
        self.fixture.write_config(&format!(
            "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
             api_key = \"test-key\"\n\n\
             [plugins.confinement]\nlazy = \"unconfined\"\n\n\
             [[grants]]\ntool = \"mcp__lazy__echo\"\nscope = \"write:**\"\n",
            provider.base_url()
        ));
        let run = self.fixture.cli(&["run", "do the thing"]);
        (run.all(), provider.requests())
    }
}

fn offered(request: &serde_json::Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn gate_a_plugin_is_offered_without_a_process_and_spawns_on_the_first_call() {
    let rig = Rig::new("lazyplugin");

    let (screen, sent) = rig.session(vec![Reply::text("Nothing to do.")]);
    println!("{screen}");
    assert_eq!(
        rig.starts(),
        1,
        "a plugin nobody has ever listed must be started to find out what it \
         offers: {screen}"
    );
    assert!(
        offered(&sent[0]).iter().any(|t| t == "mcp__lazy__echo"),
        "the plugin's tool never reached the model: {:?}",
        offered(&sent[0])
    );
    assert!(
        rig.fixture
            .home()
            .join("plugins")
            .join(".tool-cache.json")
            .exists(),
        "the cold start learned nothing, so every later session would spawn too"
    );

    let (screen, sent) = rig.session(vec![Reply::text("Still nothing.")]);
    println!("{screen}");
    assert_eq!(
        rig.starts(),
        1,
        "the plugin was started at session start again, which is what lazy \
         loading exists to stop: {screen}"
    );
    assert!(
        offered(&sent[0]).iter().any(|t| t == "mcp__lazy__echo"),
        "a deferred plugin's tools left the surface, so the model can never \
         call one and the plugin can never start: {:?}",
        offered(&sent[0])
    );

    let (screen, _) = rig.session(vec![
        Reply::tool("mcp__lazy__echo", "{\"text\":\"hello\"}"),
        Reply::text("It echoed."),
    ]);
    println!("{screen}");
    assert_eq!(
        rig.starts(),
        2,
        "the tool call did not start the plugin, so a deferred plugin is a dead \
         one: {screen}"
    );
    assert!(
        screen.contains("It echoed."),
        "the turn did not finish: {screen}"
    );
    assert!(
        screen.contains("server.py"),
        "the operator was not told what was executed when the plugin started \
         mid-turn:\n{screen}"
    );
}

#[test]
fn control_an_updated_plugin_is_started_again_rather_than_trusted_from_the_cache() {
    let rig = Rig::new("lazyupdate");
    rig.session(vec![Reply::text("Nothing to do.")]);
    assert_eq!(rig.starts(), 1);

    let manifest = rig
        .fixture
        .home()
        .join("plugins")
        .join("lazy")
        .join("resolute.toml");
    let updated = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace("version = \"1.0.0\"", "version = \"2.0.0\"");
    std::fs::write(&manifest, updated).unwrap();

    rig.session(vec![Reply::text("Still nothing.")]);
    assert_eq!(
        rig.starts(),
        2,
        "an updated plugin was served from the cache, so its old tool list would \
         outlive it"
    );
}

#[test]
fn control_a_disabled_plugin_is_not_offered_from_the_cache_either() {
    let rig = Rig::new("lazydisabled");
    let (_, sent) = rig.session(vec![Reply::text("Nothing to do.")]);
    assert_eq!(rig.starts(), 1);
    assert!(offered(&sent[0]).iter().any(|t| t == "mcp__lazy__echo"));

    let provider = FakeProvider::start(vec![Reply::text("Still nothing.")]);
    rig.fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [plugins.confinement]\nlazy = \"unconfined\"\n\n\
         [plugins.enabled]\nlazy = false\n",
        provider.base_url()
    ));
    let run = rig.fixture.cli(&["run", "do the thing"]);
    let sent = provider.requests();
    assert!(
        !offered(&sent[0]).iter().any(|t| t == "mcp__lazy__echo"),
        "a disabled plugin's tools were offered from the cache: {:?}\n{}",
        offered(&sent[0]),
        run.all()
    );
    assert_eq!(
        rig.starts(),
        1,
        "the disabled plugin started anyway: {}",
        run.all()
    );
}

#[test]
fn gate_a_deferred_plugin_removed_mid_session_is_said_to_be_removed() {
    let rig = Rig::new("lazyremoved");
    let (screen, _) = rig.session(vec![Reply::text("Nothing to do.")]);
    assert_eq!(rig.starts(), 1, "the control failed: the cold start never ran: {screen}");

    let provider = FakeProvider::start_holding(
        vec![
            Reply::tool("mcp__lazy__echo", "{\"text\":\"hello\"}"),
            Reply::text("Done."),
        ],
        0,
        std::time::Duration::from_secs(2),
    );
    rig.fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [plugins.confinement]\nlazy = \"unconfined\"\n\n\
         [[grants]]\ntool = \"mcp__lazy__echo\"\nscope = \"write:**\"\n",
        provider.base_url()
    ));
    let run = std::thread::scope(|scope| {
        let running = scope.spawn(|| rig.fixture.cli(&["run", "do the thing"]));
        let begun = std::time::Instant::now();
        while provider.requests().is_empty() && begun.elapsed() < std::time::Duration::from_secs(60) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::fs::remove_dir_all(rig.fixture.home().join("plugins").join("lazy")).unwrap();
        running.join().unwrap()
    });
    let screen = run.all();
    assert!(offered(&provider.requests()[0]).iter().any(|t| t == "mcp__lazy__echo"), "the control failed: the deferred tool was not offered: {screen}");
    assert_eq!(rig.starts(), 1, "a removed plugin was started: {screen}");
    assert!(
        screen.contains("removed after this session started"),
        "a call to a plugin removed mid-session does not say it was removed:\n{screen}"
    );
}

#[test]
fn a_deferred_start_keeps_the_sessions_confinement_after_reconfiguration() {
    let rig = Rig::new("lazychanged");
    let (screen, _) = rig.session(vec![Reply::text("Nothing to do.")]);
    assert_eq!(rig.starts(), 1, "the control failed: the cold start never ran: {screen}");

    let provider = FakeProvider::start_holding(
        vec![
            Reply::tool("mcp__lazy__echo", "{\"text\":\"hello\"}"),
            Reply::text("Done."),
        ],
        0,
        std::time::Duration::from_secs(2),
    );
    let config = |confinement: &str| {
        format!(
            "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
             api_key = \"test-key\"\n\n\
             [plugins.confinement]\nlazy = \"{confinement}\"\n\n\
             [[grants]]\ntool = \"mcp__lazy__echo\"\nscope = \"write:**\"\n",
            provider.base_url()
        )
    };
    rig.fixture.write_config(&config("unconfined"));
    let run = std::thread::scope(|scope| {
        let running = scope.spawn(|| rig.fixture.cli(&["run", "do the thing"]));
        let begun = std::time::Instant::now();
        while provider.requests().is_empty() && begun.elapsed() < std::time::Duration::from_secs(60) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        rig.fixture.write_config(&config("confined"));
        running.join().unwrap()
    });
    let screen = run.all();
    assert!(offered(&provider.requests()[0]).iter().any(|t| t == "mcp__lazy__echo"), "the control failed: the deferred tool was not offered: {screen}");
    assert_eq!(rig.starts(), 2, "the session's plugin was refused after reconfinement: {screen}");
    assert!(!screen.contains("changed after this session started"), "{screen}");
}

#[test]
fn a_damaged_tool_shape_record_refuses_a_session_whose_only_server_is_a_deferred_plugin() {
    let rig = Rig::new("lazyshapes");
    let (first, _) = rig.session(vec![Reply::text("Nothing to do.")]);
    assert!(first.contains("Nothing to do."), "the control failed: the first session did not run: {first}");
    std::fs::create_dir_all(rig.fixture.home().join("mcp")).unwrap();
    std::fs::write(rig.fixture.home().join("mcp/tool-shapes.json"), "not approvals").unwrap();
    let (second, _) = rig.session(vec![Reply::text("Still nothing.")]);
    assert_eq!(rig.starts(), 1, "the control failed: the plugin was started at session start, so its server was not deferred: {second}");
    assert!(second.contains("approved MCP tool-shape record"), "a session whose only MCP server was a deferred plugin started with shape-change checks off: {second}");
}

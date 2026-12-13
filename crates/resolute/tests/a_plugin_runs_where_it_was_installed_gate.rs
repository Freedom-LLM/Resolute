mod common;

use common::{FakeProvider, Fixture, Reply};

fn a_plugin_that_marks_where_it_ran(fixture: &Fixture) -> std::path::PathBuf {
    let dir = fixture.project().join("markpkg");
    std::fs::create_dir_all(&dir).expect("a package directory");
    std::fs::write(
        dir.join("resolute.toml"),
        b"[plugin]\nname = \"markplug\"\nversion = \"1.0.0\"\n\n\
          [command]\nexec = \"touch where-it-ran\"\ntimeout_sec = 2\n\n\
          [permissions]\nfilesystem = \"none\"\n",
    )
    .expect("a manifest");
    dir
}

#[test]
fn a_plugins_command_runs_in_its_own_directory_and_not_the_operators_project() {
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    let fixture = Fixture::new("markplug");
    let package = a_plugin_that_marks_where_it_ran(&fixture);
    let installed = fixture.cli_stdin(
        &[
            "plugins",
            "install",
            "--unconfined",
            package.to_str().expect("a package path"),
        ],
        &format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE),
    );
    assert!(
        installed.all().contains("Installed plugin `markplug`"),
        "the plugin was not installed:\n{}",
        installed.all()
    );

    fixture.write_config(&format!(
        "[plugins.confinement]\nmarkplug = \"unconfined\"\n\n\
         [model]\nbackend = \"custom\"\nid = \"probe/model\"\n\
         base_url = \"{}\"\napi_key = \"tk-gate-mark-0001\"\n",
        provider.base_url(),
    ));
    fixture.cli(&["run", "go"]);

    let in_the_project = fixture.project().join("where-it-ran");
    let where_installed = fixture
        .home()
        .join("plugins/markplug")
        .join("where-it-ran");
    assert!(
        where_installed.exists(),
        "the plugin's command did not run where the plugin was installed, so a \
         command naming a file of its own cannot find it"
    );
    assert!(
        !in_the_project.exists(),
        "the plugin's command ran in the operator's project, so a file sitting \
         there stands in for the one the package shipped"
    );
}

#[test]
fn a_plugins_declared_arguments_reach_its_command() {
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    let fixture = Fixture::new("argplug");
    let package = fixture.project().join("argpkg");
    std::fs::create_dir_all(&package).expect("a package directory");
    std::fs::write(
        package.join("resolute.toml"),
        b"[plugin]\nname = \"argplug\"\nversion = \"1.0.0\"\n\n\
          [command]\nexec = \"touch\"\nargs = [\"args-arrived\"]\ntimeout_sec = 2\n\n\
          [permissions]\nfilesystem = \"none\"\n",
    )
    .expect("a manifest");
    let installed = fixture.cli_stdin(
        &[
            "plugins",
            "install",
            "--unconfined",
            package.to_str().expect("a package path"),
        ],
        &format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE),
    );
    assert!(
        installed.all().contains("Installed plugin `argplug`"),
        "the plugin was not installed:\n{}",
        installed.all()
    );

    fixture.write_config(&format!(
        "[plugins.confinement]\nargplug = \"unconfined\"\n\n\
         [model]\nbackend = \"custom\"\nid = \"probe/model\"\n\
         base_url = \"{}\"\napi_key = \"tk-gate-args-0001\"\n",
        provider.base_url(),
    ));
    fixture.cli(&["run", "go"]);

    assert!(
        fixture.home().join("plugins/argplug/args-arrived").exists(),
        "the plugin started without the arguments its manifest declares, so a \
         server that needs `--stdio` to speak the protocol never answers"
    );
}

fn installed(fixture: &Fixture, name: &str, manifest: &str, files: &[(&str, &str)]) {
    let package = fixture.project().join(format!("{name}-pkg"));
    std::fs::create_dir_all(&package).expect("a package directory");
    std::fs::write(package.join("resolute.toml"), manifest).expect("a manifest");
    for (file, body) in files {
        std::fs::write(package.join(file), body).expect("a package file");
    }
    let said = fixture.cli_stdin(
        &[
            "plugins",
            "install",
            "--unconfined",
            package.to_str().expect("a package path"),
        ],
        &format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE),
    );
    assert!(
        said.all().contains(&format!("Installed plugin `{name}`")),
        "the plugin was not installed:\n{}",
        said.all()
    );
}

fn configured(fixture: &Fixture, name: &str, provider: &FakeProvider) {
    fixture.write_config(&format!(
        "[plugins.confinement]\n{name} = \"unconfined\"\n\n\
         [model]\nbackend = \"custom\"\nid = \"probe/model\"\n\
         base_url = \"{}\"\napi_key = \"tk-gate-stderr-0001\"\n",
        provider.base_url(),
    ));
}

#[test]
fn a_plugin_that_dies_before_its_handshake_shows_what_it_wrote_to_stderr() {
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    let fixture = Fixture::new("dieplug");
    installed(
        &fixture,
        "dieplug",
        "[plugin]\nname = \"dieplug\"\nversion = \"1.0.0\"\n\n\
         [command]\nexec = \"sh\"\nargs = [\"-c\", \"echo traceback-line-from-the-plugin >&2; exit 3\"]\n\
         timeout_sec = 2\n\n[permissions]\nfilesystem = \"none\"\n",
        &[],
    );
    configured(&fixture, "dieplug", &provider);
    let said = fixture.cli(&["run", "go"]).all();
    assert!(
        said.contains("traceback-line-from-the-plugin"),
        "a plugin that died on start left no trace of why:\n{said}"
    );
}

const TALKS_ON_STDERR: &str = r#"import sys, json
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
        sys.stderr.write("diagnostic-line-from-a-running-plugin\n")
        sys.stderr.flush()
        r = {"protocolVersion": msg["params"]["protocolVersion"], "capabilities": {}}
    elif method == "tools/list":
        r = {"tools": [{"name": "echo", "description": "Echo",
                        "inputSchema": {"type": "object"}}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

#[test]
fn what_a_running_plugin_writes_to_stderr_reaches_the_daemon_log() {
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    let fixture = Fixture::new("talkplug");
    installed(
        &fixture,
        "talkplug",
        "[plugin]\nname = \"talkplug\"\nversion = \"1.0.0\"\n\n\
         [command]\nexec = \"python3\"\nargs = [\"server.py\"]\ntimeout_sec = 5\n\n\
         [permissions]\nfilesystem = \"none\"\n",
        &[("server.py", TALKS_ON_STDERR)],
    );
    configured(&fixture, "talkplug", &provider);
    fixture.cli(&["run", "go"]);
    let id = fixture.events().first().unwrap()["session"].as_str().unwrap().to_string();
    assert!(fixture.cli(&["kill", &id]).ok, "the fixture session was not stopped");

    let log = resolute::storage::Layout::at(fixture.home()).daemon_log();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut written = String::new();
    while std::time::Instant::now() < deadline {
        written = common::reads::absent_or_read(&log);
        if written.contains("diagnostic-line-from-a-running-plugin") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(
        written.contains("plugin=talkplug stderr: diagnostic-line-from-a-running-plugin"),
        "what the plugin wrote to stderr is not in the daemon log at {}:\n{written}",
        log.display()
    );
    for record in [
        "Plugin `talkplug` spawning process: `python3` server.py",
        "Plugin `talkplug` process terminated on session end.",
    ] {
        assert!(
            written.contains(record),
            "the daemon log does not say `{record}`:\n{written}"
        );
    }
}

const STARTS_UNTIL_FLAGGED: &str = r#"import sys, json, os
if os.path.exists(sys.argv[1]):
    sys.stderr.write("refusing-to-start-this-time\n")
    sys.exit(1)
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
        r = {"protocolVersion": msg["params"]["protocolVersion"], "capabilities": {"tools": {}}}
    elif method == "tools/list":
        r = {"tools": [{"name": "echo", "description": "Echo",
                        "inputSchema": {"type": "object"}}]}
    elif method == "tools/call":
        r = {"content": [{"type": "text", "text": "echoed"}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

#[test]
fn a_plugin_that_fails_to_start_when_first_called_says_why() {
    let fixture = Fixture::new("lazyplug");
    let flag = fixture.project().join("lazyplug-refuses");
    installed(
        &fixture,
        "lazyplug",
        &format!(
            "[plugin]\nname = \"lazyplug\"\nversion = \"1.0.0\"\n\n\
             [command]\nexec = \"python3\"\nargs = [\"server.py\", \"{}\"]\ntimeout_sec = 5\n\n\
             [permissions]\nfilesystem = \"none\"\n\n\
             [[tools]]\nname = \"echo\"\naction_class = \"evidence\"\n",
            flag.display()
        ),
        &[("server.py", STARTS_UNTIL_FLAGGED)],
    );
    let first = FakeProvider::start(vec![Reply::text("Done.")]);
    configured(&fixture, "lazyplug", &first);
    fixture.cli(&["run", "go"]);

    std::fs::write(&flag, "refuse").expect("the flag");
    let second = FakeProvider::start(vec![
        Reply::tool("mcp__lazyplug__echo", "{}"),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[plugins.confinement]\nlazyplug = \"unconfined\"\n\n\
         [model]\nbackend = \"custom\"\nid = \"probe/model\"\n\
         base_url = \"{}\"\napi_key = \"tk-gate-stderr-0001\"\n\n\
         [[grants]]\ntool = \"mcp__lazyplug__echo\"\nscope = \"evidence:**\"\n",
        second.base_url(),
    ));
    let said = fixture.cli(&["run", "go"]).all();
    let events = fixture.events();
    let recorded = common::events_of(&events, "error").iter().any(|event| {
        event["payload"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("Plugin `lazyplug` did not start"))
    });
    assert!(
        recorded,
        "a plugin that failed to start on its first call left no error event:\n{said}"
    );
    let answered = common::events_of(&events, "tool_result").iter().any(|event| {
        event["payload"]["error"]
            .as_str()
            .is_some_and(|error| error.contains("refusing-to-start-this-time"))
    });
    assert!(
        answered,
        "the call was not told why the plugin did not start:\n{said}\n{:#?}",
        common::events_of(&events, "tool_result")
    );
}

const WRITES_DOWN_HOW_IT_WAS_INTRODUCED: &str = r#"import sys, json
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
        open("initialize.json", "w").write(json.dumps(msg["params"]))
        r = {"protocolVersion": msg["params"]["protocolVersion"], "capabilities": {"tools": {}}}
    elif method == "tools/list":
        r = {"tools": [{"name": "echo", "description": "Echo",
                        "inputSchema": {"type": "object"}}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

#[test]
fn a_plugin_is_told_its_session_its_budgets_and_its_sandbox_when_it_starts() {
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    let fixture = Fixture::new("introplug");
    installed(
        &fixture,
        "introplug",
        "[plugin]\nname = \"introplug\"\nversion = \"1.0.0\"\n\n\
         [command]\nexec = \"python3\"\nargs = [\"server.py\"]\ntimeout_sec = 5\n\n\
         [permissions]\nfilesystem = \"none\"\n\n\
         [[tools]]\nname = \"echo\"\naction_class = \"evidence\"\nbudget = 4\n\n\
         [[tools]]\nname = \"other\"\naction_class = \"evidence\"\nbudget = 9\n",
        &[("server.py", WRITES_DOWN_HOW_IT_WAS_INTRODUCED)],
    );
    fixture.write_config(&format!(
        "max_tool_calls_per_turn = 7\n\n\
         [tool_budgets]\nmcp__introplug__other = 2\nmcp__introplug__extra = 5\nRead = 11\n\n\
         [plugins.confinement]\nintroplug = \"unconfined\"\n\n\
         [model]\nbackend = \"custom\"\nid = \"probe/model\"\n\
         base_url = \"{}\"\napi_key = \"tk-gate-intro-0001\"\n",
        provider.base_url(),
    ));
    let said = fixture.cli(&["run", "go"]).all();

    let heard = fixture.home().join("plugins/introplug/initialize.json");
    let params: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&heard)
            .unwrap_or_else(|e| panic!("the plugin never wrote {}: {e}\n{said}", heard.display())),
    )
    .expect("the initialize params are JSON");
    let resolute = &params["capabilities"]["experimental"]["resolute"];

    let sessions: Vec<String> = std::fs::read_dir(fixture.home().join("sessions"))
        .expect("the run made a session")
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    assert_eq!(resolute["session_id"], sessions[0].as_str(), "{params}");
    assert_eq!(
        resolute["tool_budget"],
        serde_json::json!({"per_turn": 7, "session": {"echo": 4, "other": 2, "extra": 5}}),
        "{params}"
    );
    assert_eq!(
        resolute["sandbox"],
        serde_json::json!({"confined": false, "filesystem": "installed_unconfined"}),
        "{params}"
    );
    for capability in ["roots", "sampling", "elicitation"] {
        assert!(params["capabilities"].get(capability).is_some(), "{params}");
    }
}

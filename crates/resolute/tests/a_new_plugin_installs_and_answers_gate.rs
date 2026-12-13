mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

use common::{FakeProvider, Fixture, Reply, processes};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const NAME: &str = "demo-plugin";
const TOOL: &str = resolute::cli::plugins_cmd::STARTER_TOOL;
const SDK_HALF: &str = "the scaffolded server speaking MCP through the official Python SDK";
const SDK_RUN: &str = "this gate with the MCP Python SDK importable by python3 (python3 -m pip install --target <dir> 'mcp>=1.2,<2', then PYTHONPATH=<dir>)";

#[test]
fn sdk_repair_guidance_shell_quotes_the_scaffold_requirement() {
    let requirement = resolute::cli::plugins_cmd::SDK_REQUIREMENT;
    let install = format!("python3 -m pip install --target <dir> '{requirement}', then PYTHONPATH=<dir>");
    assert!(SDK_RUN.contains(&install), "the test owner updates the SDK repair command to shell-quote the scaffold requirement {requirement} and retries");
    println!("measured SDK repair guidance against the shell-quoted scaffold requirement {requirement} without importing or installing packages");
}

fn scaffolded(fixture: &Fixture) -> PathBuf {
    let made = fixture.cli(&["plugins", "new", NAME]);
    assert!(made.ok, "plugins new failed: {}", made.all());
    fixture.project().join(NAME)
}

fn sdk_missing(dir: &Path) -> Option<String> {
    let probe = Command::new("python3")
        .args(["-c", "import mcp.server.fastmcp"])
        .current_dir(dir)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output();
    match probe {
        Ok(out) if out.status.success() => None,
        Ok(out) => Some(format!(
            "python3 cannot import mcp.server.fastmcp here: {}",
            String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or_default()
        )),
        Err(why) => Some(format!("python3 could not be started: {why}")),
    }
}

fn protocol_version(dir: &Path) -> String {
    let asked = Command::new("python3")
        .args(["-c", "from mcp.types import LATEST_PROTOCOL_VERSION; print(LATEST_PROTOCOL_VERSION)"])
        .current_dir(dir)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .expect("python3 answers once the probe passed");
    String::from_utf8_lossy(&asked.stdout).trim().to_string()
}

fn sdk_folder() -> PathBuf {
    let found = Command::new("python3")
        .args(["-c", "import mcp, pathlib; print(pathlib.Path(mcp.__file__).resolve().parent.parent)"])
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .expect("python3 answers once the probe passed");
    PathBuf::from(String::from_utf8_lossy(&found.stdout).trim())
}

fn copied(from: &Path, to: &Path, budget: &mut usize) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|why| format!("{}: {why}", to.display()))?;
    for entry in std::fs::read_dir(from).map_err(|why| format!("{}: {why}", from.display()))? {
        let entry = entry.map_err(|why| why.to_string())?;
        let kind = entry.file_type().map_err(|why| why.to_string())?;
        if entry.file_name() == "__pycache__" || kind.is_symlink() {
            continue;
        }
        if *budget == 0 {
            return Err(format!("the folder holding the SDK, {}, has more files than a plugin may carry", from.display()));
        }
        *budget -= 1;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copied(&entry.path(), &target, budget)?;
        } else {
            std::fs::copy(entry.path(), &target).map_err(|why| format!("{}: {why}", target.display()))?;
        }
    }
    Ok(())
}

struct Speaker {
    server: processes::Owned,
    input: std::process::ChildStdin,
    lines: mpsc::Receiver<String>,
}

impl Speaker {
    fn start(dir: &Path) -> Speaker {
        let mut server = processes::Owned::adopt(
            Command::new("python3")
                .arg("server.py")
                .current_dir(dir)
                .env("PYTHONDONTWRITEBYTECODE", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("python3 starts the scaffolded server"),
        );
        let input = server.take_stdin().expect("the server's input");
        let output = server.take_stdout().expect("the server's output");
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(output).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        Speaker { server, input, lines }
    }

    fn send(&mut self, message: Value) {
        writeln!(self.input, "{message}").expect("the server reads its input");
        self.input.flush().expect("the server reads its input");
    }

    fn ask(&mut self, id: u64, method: &str, params: Value) -> Result<Value, String> {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let line = self
            .lines
            .recv_timeout(Duration::from_secs(20))
            .map_err(|_| format!("no answer to {method} within 20 s"))?;
        let reply: Value = serde_json::from_str(&line).map_err(|why| format!("{method} answered with something other than JSON ({why}): {line}"))?;
        match (reply.get("id"), reply.get("result")) {
            (Some(answered), Some(result)) if *answered == json!(id) => Ok(result.clone()),
            _ => Err(format!("{method} was not answered with a result: {reply}")),
        }
    }
}

fn exchange(dir: &Path) -> Result<(Value, Vec<String>, Value), String> {
    let mut speaker = Speaker::start(dir);
    let introduced = speaker.ask(1, "initialize", json!({
        "protocolVersion": protocol_version(dir),
        "capabilities": {},
        "clientInfo": {"name": "gate", "version": "0"},
    }))?;
    speaker.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let listed = speaker.ask(2, "tools/list", json!({}))?;
    let names = listed["tools"]
        .as_array()
        .ok_or_else(|| format!("tools/list holds no tools array: {listed}"))?
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_string))
        .collect();
    let called = speaker.ask(3, "tools/call", json!({"name": TOOL, "arguments": {"name": "World"}}))?;
    speaker.server.kill_hard();
    Ok((introduced, names, called))
}

fn finished_within(mut command: Command, limit: Duration) -> std::process::Output {
    let started = processes::Owned::adopt(
        command
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the command starts"),
    );
    let pid = started.pid();
    let (sender, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(started.output());
    });
    finished
        .recv_timeout(limit)
        .unwrap_or_else(|_| {
            let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
            panic!("the command did not finish within {limit:?}")
        })
        .expect("the command's output")
}

fn installed(fixture: &Fixture, package: &Path, confinement: &str) -> String {
    let said = fixture.cli_stdin(
        &["plugins", "install", confinement, package.to_str().expect("a package path")],
        &format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE),
    );
    said.all()
}

#[test]
fn a_new_plugin_is_a_package_the_real_install_takes_and_lists() {
    let fixture = Fixture::new("plugin-new-install");
    fixture.write_config("[dashboard]\nenabled = false\n");
    let package = scaffolded(&fixture);
    for (file, _) in resolute::cli::plugins_cmd::starter_files(NAME) {
        assert!(package.join(file).is_file(), "plugins new wrote no {file}");
    }

    let manifest = std::fs::read_to_string(package.join("resolute.toml")).unwrap();
    let header = resolute::contribution::Header::parse(NAME, &manifest).unwrap_or_else(|err| panic!("the scaffold's header does not parse: {err}"));
    assert_eq!(header.kind, resolute::contribution::Kind::Plugin);
    assert!(header.requires.allows_current(), "the scaffold asks for a Resolute this build is not");
    let loaded = resolute::plugin::manifest::load(NAME, &manifest, env!("CARGO_PKG_VERSION"))
        .unwrap_or_else(|err| panic!("the scaffold's plugin manifest does not load: {err}"));
    assert!(loaded.warnings.is_empty(), "the scaffold's manifest draws warnings: {:?}", loaded.warnings);
    assert_eq!(loaded.manifest.command.exec, "python3");
    assert_eq!(loaded.manifest.command.args, ["server.py"]);
    assert_eq!(loaded.manifest.declared_class(TOOL), Some(resolute::tools::ToolClass::Neutral), "the starter tool is not declared, so it asks before every call");

    let readme = std::fs::read_to_string(package.join("README.md")).unwrap();
    for step in [format!("python3 -m pip install --target {NAME}/vendor -r {NAME}/requirements.txt"), format!("python3 {NAME}/test_server.py"), format!("resolute plugins install ./{NAME}")] {
        assert!(readme.contains(&step), "the README does not give `{step}`, so its steps need different working folders:\n{readme}");
    }
    let said = installed(&fixture, &package, "--unconfined");
    assert!(said.contains(&format!("Installed plugin `{NAME}`")), "the real install path did not take the scaffold:\n{said}");
    assert!(fixture.home().join("plugins").join(NAME).join("server.py").is_file(), "the install did not carry the server:\n{said}");

    let listed = fixture.cli(&["plugins", "list"]);
    assert!(listed.ok && listed.stdout.contains(NAME), "plugins list does not show it: {}", listed.all());
    let status = fixture.cli(&["plugins", "status"]);
    assert!(status.ok && status.stdout.contains(NAME), "plugins status does not show it: {}", status.all());
    let off = fixture.cli(&["plugins", "disable", NAME]);
    assert!(off.ok, "plugins disable failed: {}", off.all());
    let on = fixture.cli(&["plugins", "enable", NAME]);
    assert!(on.ok, "plugins enable failed: {}", on.all());
}

#[test]
fn plugins_new_refuses_an_existing_folder_and_a_name_no_plugin_can_carry() {
    let fixture = Fixture::new("plugin-new-refusals");
    let package = scaffolded(&fixture);
    std::fs::write(package.join("server.py"), "mine").unwrap();
    let again = fixture.cli(&["plugins", "new", NAME]);
    assert!(!again.ok, "a second plugins new succeeded: {}", again.all());
    assert!(again.all().contains("nothing was written over it") && again.all().contains("choose another name"), "the refusal does not say what to do: {}", again.all());
    assert_eq!(std::fs::read_to_string(package.join("server.py")).unwrap(), "mine", "plugins new wrote over a folder that was there");

    for bad in ["two__parts", "dotted.name", "-leading", "has space", "Ünï", "", "ok\"#x", "a\\u0041", "x\"#/y"] {
        let said = fixture.cli(&["plugins", "new", bad]);
        assert!(!said.ok, "plugins new took `{bad}`: {}", said.all());
        assert!(said.all().contains("cannot name a plugin") && said.all().contains("Choose a name"), "the refusal of `{bad}` does not say how to fix it: {}", said.all());
        if !bad.is_empty() {
            assert!(!fixture.project().join(bad).exists(), "plugins new left `{bad}` behind");
        }
    }
    let bare = fixture.cli(&["plugins", "new"]);
    assert!(!bare.ok && bare.all().contains("plugins new <name>"), "plugins new without a name does not say how to run it: {}", bare.all());
}

#[test]
fn a_new_plugins_server_answers_initialize_and_tools_list_over_stdio() {
    let fixture = Fixture::new("plugin-new-speaks");
    let package = scaffolded(&fixture);
    if let Some(why) = sdk_missing(&package) {
        return enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, SDK_HALF, &why, SDK_RUN);
    }

    let (introduced, names, called) = exchange(&package).unwrap_or_else(|why| panic!("the scaffolded server did not speak MCP: {why}"));
    assert_eq!(introduced["serverInfo"]["name"], NAME, "{introduced}");
    assert!(introduced["capabilities"].get("tools").is_some(), "initialize declares no tools capability: {introduced}");
    assert!(names.iter().any(|name| name == TOOL), "tools/list does not hold `{TOOL}`: {names:?}");
    assert_eq!(called["content"][0]["text"], "Hello, World!", "{called}");

    let own_test = finished_within(
        { let mut run = Command::new("python3"); run.arg("test_server.py").current_dir(&package); run },
        Duration::from_secs(60),
    );
    assert!(own_test.status.success(), "the scaffold's own test fails:\n{}", String::from_utf8_lossy(&own_test.stderr));
    let as_the_readme_says = finished_within(
        { let mut run = Command::new("python3"); run.arg(format!("{NAME}/test_server.py")).current_dir(fixture.project()); run },
        Duration::from_secs(60),
    );
    assert!(as_the_readme_says.status.success(), "the README's test step fails when run as written, from the folder that holds the plugin:\n{}", String::from_utf8_lossy(&as_the_readme_says.stderr));

    let control = fixture.project().join("renamed");
    std::fs::create_dir_all(&control).unwrap();
    for (file, body) in resolute::cli::plugins_cmd::starter_files(NAME) {
        std::fs::write(control.join(file), body.replace(&format!("def {TOOL}("), "def wave(")).unwrap();
    }
    let (_, control_names, _) = exchange(&control).unwrap_or_else(|why| panic!("the control server did not answer: {why}"));
    assert!(control_names.iter().any(|name| name == "wave") && !control_names.iter().any(|name| name == TOOL), "the control failed: a server without `{TOOL}` still listed it: {control_names:?}");
    let control_test = finished_within(
        { let mut run = Command::new("python3"); run.arg("test_server.py").current_dir(&control); run },
        Duration::from_secs(60),
    );
    assert!(!control_test.status.success(), "the control failed: the scaffold's test passes against a server without `{TOOL}`");
}

fn called_in_a_session(tag: &str, confinement: &str) -> Option<String> {
    let fixture = Fixture::new(tag);
    let package = scaffolded(&fixture);
    if let Some(why) = sdk_missing(&package) {
        return Some(why);
    }
    if enforcement::free_bytes(&fixture.root) < enforcement::SCRATCH_FLOOR {
        return Some("the scratch disk is below the shared floor, and the SDK is copied beside the server".to_string());
    }
    let mut budget = 5_000;
    copied(&sdk_folder(), &package.join("vendor"), &mut budget).unwrap_or_else(|why| panic!("the SDK could not be put beside the server: {why}"));
    let said = installed(&fixture, &package, &format!("--{confinement}"));
    assert!(said.contains(&format!("Installed plugin `{NAME}`")), "the {confinement} install did not take the scaffold:\n{said}");

    let provider = FakeProvider::start(vec![
        Reply::tool(&format!("mcp__{NAME}__{TOOL}"), r#"{"name":"World"}"#),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[dashboard]\nenabled = false\n\n[plugins.confinement]\n\"{NAME}\" = \"{confinement}\"\n\n\
         [model]\nbackend = \"custom\"\nid = \"probe/model\"\n\
         base_url = \"{}\"\napi_key = \"tk-gate-plugin-new-0001\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run", "greet World"], "y\n");
    let asked = serde_json::to_string(&provider.requests()).unwrap();
    assert!(
        asked.contains(&format!("mcp__{NAME}__{TOOL}")),
        "the session never offered the scaffold's tool to the model ({confinement}): {}\n{asked}",
        run.all()
    );
    assert!(asked.contains("Hello, World!"), "the tool's answer never reached the model ({confinement}): {}\n{asked}", run.all());
    None
}

#[test]
fn a_new_plugins_tool_is_called_in_a_session() {
    if let Some(why) = called_in_a_session("plugin-new-session", "unconfined") {
        enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, SDK_HALF, &why, SDK_RUN);
    }
}

#[test]
fn a_new_plugins_tool_is_called_in_a_session_from_its_confined_install() {
    if !resolute::sandbox::spawn::Sandbox::available() {
        return enforcement::stood_down("a confined plugin started in a session", resolute::sandbox::spawn::unavailable_reason(), "crates/resolute/ops/verify-plugin-egress-in-container.sh");
    }
    if let Some(why) = called_in_a_session("plugin-new-confined", "confined") {
        enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, SDK_HALF, &why, SDK_RUN);
    }
}

fn a_python3_that(fixture: &Fixture, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = fixture.root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let program = dir.join("python3");
    std::fs::write(&program, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

#[test]
fn plugins_new_says_who_installs_pip_when_the_first_step_would_fail() {
    let fixture = Fixture::new("plugin-new-pip");
    let without = a_python3_that(&fixture, "no-pip", "exit 1");
    let said = fixture.cli_with_path(&["plugins", "new", "first"], Some(&without));
    assert!(said.ok, "plugins new failed: {}", said.all());
    assert!(
        said.stdout.contains("has no pip") && said.stdout.contains("sudo apt install python3-pip") && said.stdout.contains("The operator"),
        "on a machine whose python3 has no pip, plugins new printed a first step that fails and did not say who fixes it: {}",
        said.all()
    );

    let without_site = a_python3_that(&fixture, "no-site", "exec /usr/bin/python3 -S \"$@\"");
    let isolated = fixture.cli_with_path(&["plugins", "new", "pip"], Some(&without_site));
    assert!(isolated.ok && isolated.stdout.contains("has no pip"), "a starter folder named pip was taken for an installed pip: {}", isolated.all());

    let with = a_python3_that(&fixture, "with-pip", "exit 0");
    let control = fixture.cli_with_path(&["plugins", "new", "second"], Some(&with));
    assert!(control.ok && control.stdout.contains("python3 -m pip install --target second/vendor"), "the control failed: {}", control.all());
    assert!(!control.stdout.contains("has no pip") && !control.stdout.contains("could not be checked"), "with pip present, plugins new still said pip is missing: {}", control.all());

    let hangs = a_python3_that(&fixture, "hangs", "exec sleep 60");
    let started = std::time::Instant::now();
    let slow = fixture.cli_with_path(&["plugins", "new", "third"], Some(&hangs));
    assert!(started.elapsed() < Duration::from_secs(20), "plugins new waited {:?} on a python3 that never answers", started.elapsed());
    assert!(slow.ok && slow.stdout.contains("could not be checked") && slow.stdout.contains("sudo apt install python3-pip"), "{}", slow.all());
}

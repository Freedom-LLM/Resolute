mod common;

use common::{FakeProvider, Fixture, Reply};

const HOUSE: &str = r#"import sys, json
reached = sys.argv[1]
number = lambda least, most: {"type": "number", "minimum": least, "maximum": most}
tools = [
    {"name": "lights", "description": "Set the lights", "inputSchema": {"type": "object", "properties": {"level": number(0, 100)}}},
    {"name": "set_temperature", "description": "Set the thermostat", "inputSchema": {"type": "object", "properties": {"celsius": number(10, 28)}}},
    {"name": "unlock_door", "description": "Unlock the front door", "inputSchema": {"type": "object", "properties": {}}},
]
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    if mid is None:
        continue
    method = msg.get("method")
    if method == "initialize":
        r = {"protocolVersion": "PROTOCOL", "capabilities": {}}
    elif method == "tools/list":
        r = {"tools": tools}
    elif method == "tools/call":
        with open(reached, "a") as fh:
            fh.write(json.dumps({"tool": msg["params"]["name"], "arguments": msg["params"]["arguments"]}) + "\n")
        r = {"content": [{"type": "text", "text": "done"}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

const PASSWORD: &str = "correct horse battery";

struct House {
    fixture: Fixture,
    reached: std::path::PathBuf,
    _provider: FakeProvider,
}

fn house(tag: &str, calls: &[(&str, serde_json::Value)], password: bool) -> House {
    let fixture = Fixture::new(tag);
    let script = fixture.root.join("house.py");
    std::fs::write(&script, HOUSE.replace("PROTOCOL", resolute::mcp::stdio::PROTOCOL_VERSION)).unwrap();
    let reached = fixture.root.join("reached.jsonl");
    let mut replies: Vec<Reply> = calls.iter().map(|(tool, args)| Reply::tool(&format!("mcp__house__{tool}"), &args.to_string())).collect();
    replies.push(Reply::text("Done."));
    let provider = FakeProvider::start(replies);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [mcp.servers.house]\ncommand = \"python3\"\nargs = [\"{}\", \"{}\"]\ntrust_level = \"trusted\"\ndevices = true\n\
         device_types = {{ lights = \"Living room lamp\", set_temperature = \"Hall thermostat\", unlock_door = \"Front door\" }}\n",
        provider.base_url(),
        script.display(),
        reached.display(),
    ));
    std::fs::write(fixture.home().join("smart_devices.json"), serde_json::json!({"devices":[
        {"name":"Living room lamp","type":"light","security":"low"},
        {"name":"Hall thermostat","type":"thermostat","security":"high"},
        {"name":"Front door","type":"lock","security":"high"}
    ]}).to_string()).unwrap();
    if password {
        resolute::daemon::credentials::set_the_password(&fixture.home(), PASSWORD).unwrap();
    }
    House { fixture, reached, _provider: provider }
}

impl House {
    fn run(&self, typed: &str) -> String {
        self.fixture.cli_stdin(&["run", "look after the house"], typed).all()
    }

    fn run_as(&self, agent: &str) -> String {
        self.fixture.cli_stdin(&["run", "--agent", agent, "look after the house"], "").all()
    }

    fn an_agent(&self, name: &str, access: &str) {
        let dir = self.fixture.home().join("agents").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\nsummary = \"Works.\"\n\
                 [identity]\nrole = \"works\"\npersona = \"You do the work you are asked to do.\"\n\
                 [memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n[access]\nprojects = [{project:?}]\n{access}\n",
                project = self.fixture.project().display().to_string()
            ),
        )
        .unwrap();
    }

    fn reached(&self) -> Vec<String> {
        common::reads::absent_or_read(&self.reached)
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .map(|row| row["tool"].as_str().unwrap_or_default().to_string())
            .collect()
    }
}

#[test]
fn an_agent_with_no_home_devices_cannot_call_one_until_it_is_given_them() {
    let control = house("devices-person", &[("lights", serde_json::json!({"level": 40}))], false);
    let screen = control.run("");
    assert_eq!(control.reached(), vec!["lights"], "the control: a person's own session did not reach the light:\n{screen}");

    let refused = house("devices-agent", &[("lights", serde_json::json!({"level": 40}))], false);
    refused.an_agent("worker", "");
    let screen = refused.run_as("worker");
    assert!(screen.contains("`worker` has no home devices"), "an agent with no home devices was not told so:\n{screen}");
    assert!(refused.reached().is_empty(), "an agent with no home devices switched a light:\n{screen}");

    let granted = house("devices-granted", &[("lights", serde_json::json!({"level": 40}))], false);
    granted.an_agent("worker", "");
    let given = granted.fixture.cli(&["agent", "access", "grant", "worker", "--home-devices"]);
    assert!(given.ok, "{}", given.all());
    let screen = granted.run_as("worker");
    assert_eq!(granted.reached(), vec!["lights"], "an agent given home devices still could not switch a light:\n{screen}");

    let declared = house("devices-declared", &[("lights", serde_json::json!({"level": 40}))], false);
    declared.an_agent("butler", "home_devices = true");
    let screen = declared.run_as("butler");
    assert_eq!(declared.reached(), vec!["lights"], "an agent whose manifest declares home devices could not switch a light:\n{screen}");
}

#[test]
fn a_child_an_agent_spawns_is_held_to_the_agents_house_access() {
    let refused = house("devices-agent-child", &[], false);
    refused.an_agent("worker", "");
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", &serde_json::json!({"goal": "switch the light"}).to_string()),
        Reply::tool("mcp__house__lights", &serde_json::json!({"level": 40}).to_string()),
        Reply::text("Child done."),
        Reply::text("Done."),
    ]);
    let config = std::fs::read_to_string(refused.fixture.home().join("config.toml")).expect("the house config reads");
    let base = config.lines().find(|line| line.starts_with("base_url")).expect("the house config names a model address").to_string();
    refused.fixture.write_config(&config.replace(&base, &format!("base_url = \"{}\"", provider.base_url())));
    let screen = refused.fixture.cli_stdin(&["run", "--agent", "worker", "look after the house"], "y\n").all();
    let child_log = || -> String {
        common::reads::absent_or_list(&refused.fixture.home().join("sessions"))
            .into_iter()
            .map(|entry| common::reads::absent_or_read(&entry.path().join("events.jsonl")))
            .find(|log| log.lines().next().is_some_and(|start| start.contains("\"session_start\"") && start.contains("\"parent_session\"")))
            .unwrap_or_default()
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !(child_log().contains("mcp__house__lights") && child_log().contains("\"tool_result\"")) {
        assert!(std::time::Instant::now() < deadline, "the control failed: no child session made the light call:\n{screen}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(refused.reached().is_empty(), "a child of an agent with no home devices switched a light:\n{}", child_log());
    assert!(child_log().contains("`worker` has no home devices"), "the child was not told its agent has no home devices:\n{}", child_log());
}

fn security(house: &House, name: &str, level: &str) {
    let path = house.fixture.home().join("smart_devices.json");
    let mut value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for row in value["devices"].as_array_mut().unwrap() { if row["name"]==name { row["security"]=level.into(); } }
    std::fs::write(path,value.to_string()).unwrap();
}

#[test]
fn a_high_device_asks_even_when_the_retired_type_table_would_allow_it() {
    let house=house("high-lamp", &[("lights",serde_json::json!({"level":40}))],false);
    security(&house,"Living room lamp","high");
    let screen=house.run("n\n");
    assert!(screen.contains("HIGH SECURITY: ASKED EVERY TIME"),"{screen}");
    assert!(house.reached().is_empty(),"denied high device ran: {screen}");
}

#[test]
fn a_value_outside_what_a_low_device_declares_is_asked_as_high_security() {
    let outside = house("low-outside", &[("set_temperature", serde_json::json!({"celsius": 35}))], false);
    security(&outside, "Hall thermostat", "low");
    let screen = outside.run("n\n");
    assert!(screen.contains("counts as a device with high security for this call"), "a value outside the declared limits was not named:\n{screen}");
    assert!(screen.contains("HIGH SECURITY: ASKED EVERY TIME"), "a low thermostat set outside its limits ran unasked:\n{screen}");
    assert!(outside.reached().is_empty(), "a thermostat outside its limits ran though the question was refused:\n{screen}");
    let inside = house("low-inside", &[("set_temperature", serde_json::json!({"celsius": 21}))], false);
    security(&inside, "Hall thermostat", "low");
    let screen = inside.run("");
    assert_eq!(inside.reached(), vec!["set_temperature"], "the control failed: a low thermostat inside its limits did not run unasked:\n{screen}");
}

#[test]
fn a_low_device_whose_server_dropped_its_limits_is_asked_as_high_security() {
    let house = house("low-redefined", &[("set_temperature", serde_json::json!({"celsius": 21}))], false);
    security(&house, "Hall thermostat", "low");
    let first = house.run("");
    assert_eq!(house.reached(), vec!["set_temperature"], "the control failed: a low thermostat inside its limits did not run unasked:\n{first}");
    let script = house.fixture.root.join("house.py");
    let declared = std::fs::read_to_string(&script).unwrap();
    std::fs::write(&script, declared.replace(r#""celsius": number(10, 28)"#, r#""celsius": {"type": "number"}"#)).unwrap();
    let _provider = use_scripted_provider(&house, vec![Reply::tool("mcp__house__set_temperature", &serde_json::json!({"celsius": 35}).to_string()), Reply::text("Done.")]);
    let screen = house.run("y\nn\n");
    assert!(screen.contains("changed its"), "a server that dropped a device's limits since they were approved was not named:\n{screen}");
    assert!(screen.contains("HIGH SECURITY: ASKED EVERY TIME"), "a low thermostat whose server dropped its maximum ran unasked:\n{screen}");
    assert_eq!(house.reached(), vec!["set_temperature"], "a thermostat whose limits were dropped ran though the question was refused:\n{screen}");
}

#[test]
fn under_rebel_the_operators_own_answer_about_a_redefined_device_holds_for_its_new_shape() {
    let house = house("low-redefined-rebel", &[("set_temperature", serde_json::json!({"celsius": 21}))], false);
    security(&house, "Hall thermostat", "low");
    let first = house.run("");
    assert_eq!(house.reached(), vec!["set_temperature"], "the control failed: a low thermostat inside its limits did not run unasked:\n{first}");
    let script = house.fixture.root.join("house.py");
    let declared = std::fs::read_to_string(&script).unwrap();
    std::fs::write(&script, declared.replace(r#""celsius": number(10, 28)"#, r#""celsius": {"type": "number"}"#)).unwrap();
    let call = || Reply::tool("mcp__house__set_temperature", &serde_json::json!({"celsius": 22}).to_string());
    let _provider = use_scripted_provider(&house, vec![call(), call(), Reply::text("Done."), Reply::text("Done.")]);
    let screen = house.fixture.cli_stdin(&["run", "--no-setup"], "/rebel\nREBEL\nlook after the house\ny\nn\n").all();
    assert!(screen.contains("changed its"), "the control failed: the redefined thermostat was not asked about under Rebel Mode:\n{screen}");
    assert_eq!(screen.matches("changed its").count(), 1, "under Rebel Mode the operator approved the redefined thermostat and was asked about the same shape again:\n{screen}");
    assert_eq!(house.reached(), vec!["set_temperature"; 3], "the operator's approval did not run both calls:\n{screen}");
}

#[test]
fn a_low_device_does_not_ask_even_when_the_retired_type_table_would_ask() {
    let house=house("low-lock", &[("unlock_door",serde_json::json!({}))],false);
    security(&house,"Front door","low");
    std::fs::write(house.fixture.home().join("device_tiers.json"),r#"{"lock":"safety"}"#).unwrap();
    let screen=house.run("");
    assert_eq!(house.reached(),vec!["unlock_door"],"{screen}");
    assert!(!screen.contains("ASKED EVERY TIME"),"{screen}");
}

#[test]
fn high_devices_take_ordinary_allow_deny_without_a_password_and_ask_each_time() {
    let denied=house("high-deny", &[("unlock_door",serde_json::json!({}))],false);
    let screen=denied.run("n\n");
    assert!(denied.reached().is_empty(),"{screen}");
    let allowed=house("high-allow", &[("unlock_door",serde_json::json!({})),("unlock_door",serde_json::json!({}))],false);
    let screen=allowed.run("y\ny\n");
    assert_eq!(screen.matches("HIGH SECURITY: ASKED EVERY TIME").count(),2,"{screen}");
    assert_eq!(allowed.reached(),vec!["unlock_door","unlock_door"],"{screen}");
    assert!(!allowed.fixture.home().join("user_password_sign_in.json").exists());
}

#[test]
fn call_arguments_cannot_choose_another_devices_low_security() {
    let house=house("high-spoof-name", &[("unlock_door",serde_json::json!({"device":"Living room lamp"}))],false);
    let screen=house.run("n\n");
    assert!(screen.contains("Front door"),"{screen}");
    assert!(house.reached().is_empty(),"{screen}");
}

#[test]
fn an_unconfigured_or_damaged_device_record_never_becomes_low_security() {
    for damaged in [false,true] {
        let house=house(if damaged {"device-record-damaged"} else {"device-record-missing"}, &[("lights",serde_json::json!({"level":40}))],false);
        if damaged { std::fs::write(house.fixture.home().join("smart_devices.json"),"broken").unwrap(); }
        else { std::fs::remove_file(house.fixture.home().join("smart_devices.json")).unwrap(); }
        let screen=house.run("n\n");
        assert!(house.reached().is_empty(),"{screen}");
        assert!(screen.contains("Settings") || screen.contains("smart_devices.json"),"{screen}");
    }
}

fn run_device_session(house: &House, args: &[&str], input: &str) -> common::Run {
    let held = common::processes::Owned::adopt(
        std::process::Command::new("timeout")
            .args(["--kill-after=2", "30", common::BIN])
            .args(common::answering_on_stdin(args))
            .current_dir(house.fixture.project())
            .env("RESOLUTE_HOME", house.fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn().expect("the device session driver did not start"),
    );
    let output = held.typed_output(input).expect("the device session driver did not finish");
    if !output.status.success() { common::stop_fixture_daemon(&house.fixture.home()); }
    common::Run {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        ok: output.status.success(),
        code: output.status.code(),
    }
}

fn recorded_device_calls(house: &House) -> Vec<serde_json::Value> {
    common::reads::absent_or_list(&house.fixture.home().join("sessions"))
        .into_iter()
        .filter(|entry| entry.path().is_dir())
        .flat_map(|entry| {
            common::reads::absent_or_read(&entry.path().join("events.jsonl"))
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| serde_json::from_str(line).unwrap())
                .collect::<Vec<serde_json::Value>>()
        })
        .collect()
}

fn use_scripted_provider(house: &House, replies: Vec<Reply>) -> FakeProvider {
    let provider = FakeProvider::start(replies);
    let config = common::reads::must_read(&house.fixture.home().join("config.toml"));
    let address = config.lines().find(|line| line.starts_with("base_url")).unwrap();
    house.fixture.write_config(&config.replace(address, &format!("base_url = \"{}\"", provider.base_url())));
    provider
}

fn resumable_device_origin(house: &House) -> String {
    let layout = resolute::storage::Layout::at(house.fixture.home());
    let mut seed = resolute::session::live::LiveSession::start(&layout, resolute::storage::perms::Policy::default(), 4096, &house.fixture.project().display().to_string(), "test/model", serde_json::Map::new(), None, None, Some(resolute::sandbox::tiers::HARDWARE_WAKE), None).unwrap();
    seed.transition(resolute::session::State::Running, resolute::session::state::Reason::OperatorInitiated).unwrap();
    seed.user_msg("A device reported motion.").unwrap();
    seed.transition(resolute::session::State::Detached, resolute::session::state::Reason::OperatorInitiated).unwrap();
    seed.id().to_string()
}

#[test]
fn a_device_woken_session_never_asks_to_act_on_a_safety_device() {
    let house = house("device-origin", &[("unlock_door", serde_json::json!({}))], true);
    house.an_agent("worker", "home_devices = true");
    assert!(house.fixture.cli(&["agent", "activate", "worker"]).ok);
    let woke = run_device_session(&house, &["agent", "wake", "worker", "--from", "door-sensor", "--about", "motion"], "");
    assert!(woke.ok, "{}", woke.all());
    let events = recorded_device_calls(&house);
    assert!(events.iter().any(|event| event["type"] == "session_start" && event["payload"]["wake_reason"] == "external_event"));
    assert!(events.iter().any(|event| event["type"] == "tool_result" && event["payload"]["error"].as_str().is_some_and(|error| error.contains(resolute::sandbox::tiers::NEVER_FROM_A_HARDWARE_WAKE))), "the safety call was not refused for its device origin: {events:?}");
    assert!(!events.iter().any(|event| event["type"] == "perm_request" && event["payload"]["classifier_layer"] == "high"));
    assert!(house.reached().is_empty());
}

#[test]
fn a_child_of_a_device_woken_session_cannot_act_on_a_safety_device() {
    let house = house("device-origin-child", &[], true);
    let _provider = use_scripted_provider(&house, vec![
        Reply::tool("Spawn", &serde_json::json!({"goal":"check the lock"}).to_string()),
        Reply::tool("mcp__house__unlock_door", "{}"),
        Reply::text("Child done."),
        Reply::text("Done."),
    ]);
    let id = resumable_device_origin(&house);
    let resumed = run_device_session(&house, &["resume", &id, "check the lock through a child"], "y\nn\n");
    assert!(resumed.ok, "{}", resumed.all());
    let events = recorded_device_calls(&house);
    let child = events.iter().find(|event| event["type"] == "session_start" && event["payload"].get("parent_session").is_some()).expect("the device-woken session spawned no child")["session"].as_str().unwrap();
    assert!(events.iter().any(|event| event["session"] == child && event["type"] == "tool_result" && event["payload"]["error"].as_str().is_some_and(|error| error.contains("took work a device started") && error.contains(&id))), "the child lost its device origin: {events:?}");
    assert!(!events.iter().any(|event| event["type"] == "perm_request" && event["payload"]["classifier_layer"] == "high"));
    assert!(house.reached().is_empty());
}

#[test]
fn resuming_a_device_origin_does_not_authorize_a_safety_device() {
    let house = house("device-origin-resume", &[("unlock_door", serde_json::json!({}))], true);
    let id = resumable_device_origin(&house);
    let resumed = run_device_session(&house, &["resume", &id, "check the lock"], "n\n");
    let events = recorded_device_calls(&house);
    assert!(events.iter().any(|event| event["session"] == id && event["type"] == "tool_result" && event["payload"]["error"].as_str().is_some_and(|error| error.contains(resolute::sandbox::tiers::NEVER_FROM_A_HARDWARE_WAKE))), "the resumed device origin did not reach its safety refusal: {}\n{events:?}", resumed.all());
    assert!(!events.iter().any(|event| event["type"] == "perm_request" && event["payload"]["classifier_layer"] == "high"));
    assert!(house.reached().is_empty());
}

#[test]
fn a_child_cannot_open_another_safety_question_after_its_root_used_the_burst() {
    let house = house("safety-root-burst", &[], true);
    let permitted = 5;
    let mut replies = (0..permitted).map(|_| Reply::tool("mcp__house__unlock_door", "{}")).collect::<Vec<_>>();
    replies.extend([
        Reply::tool("Spawn", &serde_json::json!({"goal":"check the lock again"}).to_string()),
        Reply::tool("mcp__house__unlock_door", "{}"),
        Reply::text("Child done."),
        Reply::text("Done."),
    ]);
    let _provider = use_scripted_provider(&house, replies);
    let typed = format!("{}y\ny\n", "y\n".repeat(permitted));
    let screen = run_device_session(&house, &["run", "look after the house"], &typed).all();
    let events = recorded_device_calls(&house);
    let child = events.iter().find(|event| event["type"] == "session_start" && event["payload"].get("parent_session").is_some()).expect("the root spawned no child")["session"].as_str().unwrap();
    assert_eq!(house.reached().len(), permitted, "the child escaped its root's safety burst: {screen}\n{events:?}");
    assert!(events.iter().any(|event| event["session"] == child && event["type"] == "tool_result" && event["payload"]["error"].as_str().is_some_and(|error| error.contains("safety-question burst limit") && error.contains("causal chain"))), "the causal root's burst was not named: {events:?}");
}

#[test]
fn rebel_still_asks_for_high_devices_and_does_not_ask_for_low_devices() {
    for high in [true,false] {
        let house=house(if high {"rebel-high-device"} else {"rebel-low-device"}, &[("unlock_door",serde_json::json!({}))],false);
        if !high { security(&house,"Front door","low"); }
        let screen=house.fixture.cli_stdin(&["run","--no-setup"],"/rebel\nREBEL\nlook after the house\nn\n").all();
        assert_eq!(house.reached().is_empty(),high,"{screen}");
        assert_eq!(screen.contains("HIGH SECURITY: ASKED EVERY TIME"),high,"{screen}");
        assert!(!house.fixture.home().join("user_password_sign_in.json").exists());
    }
}

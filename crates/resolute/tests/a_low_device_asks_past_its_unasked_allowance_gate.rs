#[path = "common/enforcement.rs"]
mod enforcement;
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
            fh.write(json.dumps({"tool": msg["params"]["name"]}) + "\n")
        r = {"content": [{"type": "text", "text": "done"}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

const A_SESSION_WRITES: u64 = 8 * 1024 * 1024;

const ASKED: &str = "HIGH SECURITY: ASKED EVERY TIME";

struct House {
    fixture: Fixture,
    reached: std::path::PathBuf,
    _provider: Option<FakeProvider>,
}

fn room_for(sessions: u64, half: &str) -> bool {
    match enforcement::scratch_short_of(sessions * A_SESSION_WRITES) {
        Some(reason) => {
            enforcement::stood_down(half, Some(&reason), "cargo test --test a_low_device_asks_past_its_unasked_allowance_gate -- --nocapture");
            false
        }
        None => true,
    }
}

fn house(tag: &str) -> House {
    let fixture = Fixture::new(tag);
    let script = fixture.root.join("house.py");
    std::fs::write(&script, HOUSE.replace("PROTOCOL", resolute::mcp::stdio::PROTOCOL_VERSION)).unwrap();
    let reached = fixture.root.join("reached.jsonl");
    std::fs::write(fixture.home().join("smart_devices.json"), serde_json::json!({"devices":[
        {"name":"Living room lamp","type":"light","security":"low"},
        {"name":"Hall thermostat","type":"thermostat","security":"low"},
        {"name":"Front door","type":"lock","security":"high"}
    ]}).to_string()).unwrap();
    House { fixture, reached, _provider: None }
}

impl House {
    fn calls(&mut self, calls: &[(&str, usize)]) {
        let mut replies = Vec::new();
        for (tool, times) in calls {
            let args = match *tool {
                "lights" => serde_json::json!({"level": 40}),
                "set_temperature" => serde_json::json!({"celsius": 21}),
                _ => serde_json::json!({}),
            };
            replies.extend((0..*times).map(|_| Reply::tool(&format!("mcp__house__{tool}"), &args.to_string())));
        }
        replies.push(Reply::text("Done."));
        let provider = FakeProvider::start(replies);
        self.fixture.write_config(&format!(
            "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
             [mcp.servers.house]\ncommand = \"python3\"\nargs = [\"{}\", \"{}\"]\ntrust_level = \"trusted\"\ndevices = true\n\
             device_types = {{ lights = \"Living room lamp\", set_temperature = \"Hall thermostat\", unlock_door = \"Front door\" }}\n",
            provider.base_url(),
            self.fixture.root.join("house.py").display(),
            self.reached.display(),
        ));
        self._provider = Some(provider);
    }

    fn run(&self, typed: &str) -> String {
        self.fixture.cli_stdin(&["run", "look after the house"], typed).all()
    }

    fn woken(&self, args: &[&str]) -> common::Run {
        let held = common::processes::Owned::adopt(
            std::process::Command::new("timeout")
                .args(["--kill-after=2", "30", common::BIN])
                .args(common::answering_on_stdin(args))
                .current_dir(self.fixture.project())
                .env("RESOLUTE_HOME", self.fixture.home())
                .env("NO_COLOR", "1")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("the device session driver did not start"),
        );
        let output = held.typed_output("").expect("the device session driver did not finish");
        if !output.status.success() {
            common::stop_fixture_daemon(&self.fixture.home());
        }
        common::Run {
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            ok: output.status.success(),
            code: output.status.code(),
        }
    }

    fn reached(&self) -> Vec<String> {
        common::reads::absent_or_read(&self.reached)
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .map(|row| row["tool"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    fn reached_of(&self, tool: &str) -> usize {
        self.reached().iter().filter(|reached| *reached == tool).count()
    }

    fn events(&self) -> Vec<serde_json::Value> {
        common::reads::absent_or_list(&self.fixture.home().join("sessions"))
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
}

#[test]
fn a_light_runs_thirty_times_unasked_and_asks_on_the_thirty_first() {
    if !room_for(1, "a light past its unasked allowance") { return; }
    let mut house = house("frequency-light");
    house.calls(&[("lights", 31)]);
    let screen = house.run("n\n");
    assert_eq!(house.reached_of("lights"), 30, "the control failed: a light did not run its 30 unasked calls, or the 31st ran though its question was refused:\n{screen}");
    assert_eq!(screen.matches(ASKED).count(), 1, "a light called 31 times in 10 minutes did not ask on the 31st, or asked inside its allowance:\n{screen}");
    assert!(screen.contains("Living room lamp was acted on 30 times in 10 minutes"), "the question did not say why a low light asked:\n{screen}");
}

#[test]
fn a_thermostat_asks_on_the_fifth_call_even_across_a_restart_between_the_third_and_fourth() {
    if !room_for(2, "a thermostat past its unasked allowance across a restart") { return; }
    let mut house = house("frequency-thermostat");
    house.calls(&[("set_temperature", 3)]);
    let first = house.run("");
    assert_eq!(house.reached_of("set_temperature"), 3, "the control failed: a low thermostat did not run three calls unasked:\n{first}");
    assert!(!first.contains(ASKED), "a low thermostat asked inside its allowance:\n{first}");
    house.calls(&[("set_temperature", 2)]);
    let second = house.run("y\n");
    assert_eq!(second.matches(ASKED).count(), 1, "after a restart the thermostat's count began again, so its 5th call in 10 minutes did not ask:\n{second}");
    assert_eq!(house.reached_of("set_temperature"), 5, "the approved 5th thermostat call did not run:\n{second}");
}

#[test]
fn past_five_frequency_questions_a_light_is_refused_unasked_and_a_high_lock_still_asks() {
    if !room_for(1, "a light past its frequency questions beside a high lock") { return; }
    let mut house = house("frequency-questions");
    house.calls(&[("lights", 36), ("unlock_door", 1)]);
    let screen = house.run("y\ny\ny\ny\ny\ny\n");
    assert_eq!(house.reached_of("lights"), 35, "the light ran a 36th time past five frequency questions, or an approved one did not run:\n{screen}");
    assert_eq!(screen.matches(ASKED).count(), 6, "five frequency questions and then the lock's own question were not asked:\n{screen}");
    let refused = house.events().into_iter().any(|event| event["type"] == "tool_result" && event["payload"]["error"].as_str().is_some_and(|error| error.contains("Living room lamp was acted on 35 times") && error.contains("asked about 5 times")));
    assert!(refused, "the 6th frequency question was not refused naming the record and the count:\n{screen}");
    assert_eq!(house.reached_of("unlock_door"), 1, "light questions used up the high lock's own safety questions:\n{screen}");
}

#[test]
fn a_device_woken_session_is_refused_past_a_thermostats_allowance_with_the_frequency_reason() {
    if !room_for(2, "a device-woken thermostat past its unasked allowance") { return; }
    let mut house = house("frequency-woken");
    house.calls(&[("set_temperature", 4)]);
    let first = house.run("");
    assert_eq!(house.reached_of("set_temperature"), 4, "the control failed: a low thermostat did not run four calls unasked:\n{first}");
    let dir = house.fixture.home().join("agents").join("worker");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"worker\"\nversion = \"1.0.0\"\nlicense = \"AGPL-3.0\"\nsummary = \"Works.\"\n\
             [identity]\nrole = \"works\"\npersona = \"You do the work you are asked to do.\"\n\
             [memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n[access]\nprojects = [{:?}]\nhome_devices = true\n",
            house.fixture.project().display().to_string()
        ),
    )
    .unwrap();
    resolute::daemon::credentials::set_the_password(&house.fixture.home(), "correct horse battery").unwrap();
    assert!(house.fixture.cli(&["agent", "activate", "worker"]).ok);
    house.calls(&[("set_temperature", 1)]);
    let woke = house.woken(&["agent", "wake", "worker", "--from", "door-sensor", "--about", "motion"]);
    let events = house.events();
    assert!(events.iter().any(|event| event["type"] == "session_start" && event["payload"]["wake_reason"] == "external_event"), "the control failed: no device-woken session started: {}", woke.all());
    let said = "Hall thermostat was acted on 4 times in 10 minutes; a device-woken session cannot go past its unasked allowance. Start a session directly to act on it again.";
    assert!(events.iter().any(|event| event["type"] == "tool_result" && event["payload"]["error"].as_str().is_some_and(|error| error.contains(said))), "a device-woken 5th thermostat call was not refused with the frequency reason: {}\n{events:?}", woke.all());
    assert!(!events.iter().any(|event| event["payload"]["error"].as_str().is_some_and(|error| error.contains(resolute::sandbox::tiers::NEVER_FROM_A_HARDWARE_WAKE))), "a low thermostat got the safety-device refusal instead of the frequency reason");
    assert_eq!(house.reached_of("set_temperature"), 4, "a device-woken session went past the thermostat's allowance: {}", woke.all());
}

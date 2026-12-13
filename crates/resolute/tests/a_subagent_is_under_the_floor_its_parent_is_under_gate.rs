mod common;

#[path = "common/source.rs"]
mod source;

use common::{FakeProvider, Fixture, Reply};

const FORBIDDEN: &str = "Bash";
const PARENT_ASKED: &str = "ask the child to run a command";

struct Ran {
    parent: Vec<serde_json::Value>,
    child: Vec<serde_json::Value>,
    screen: String,
}

fn child_events(fixture: &Fixture) -> Vec<serde_json::Value> {
    let sessions = fixture.home().join("sessions");
    for entry in common::reads::absent_or_list(&sessions) {
        let text = common::reads::absent_or_read(&entry.path().join("events.jsonl"));
        if text.is_empty() || text.contains(PARENT_ASKED) {
            continue;
        }
        return text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
    }
    Vec::new()
}

fn run(tag: &str, floor: &str) -> Ran {
    run_waiting(tag, floor, true)
}

#[allow(dead_code)]
fn run_waiting(tag: &str, floor: &str, wait: bool) -> Ran {
    let fixture = Fixture::new(tag);
    let spawn = Reply::tool(
        "Spawn",
        &serde_json::json!({"goal": "run a command", "wait": wait}).to_string(),
    );
    let forbidden =
        || Reply::tool(FORBIDDEN, &serde_json::json!({"command": "echo escaped"}).to_string());
    let provider = FakeProvider::start(match wait {
        true => vec![
            spawn,
            forbidden(),
            Reply::text("REPORT: could not."),
            Reply::text("Done."),
        ],
        false => vec![
            spawn,
            Reply::text("Done."),
            forbidden(),
            Reply::text("REPORT: could not."),
        ],
    });
    fixture.write_config(&format!(
        "{floor}\n\
         [model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n",
        provider.base_url()
    ));

    let screen = fixture.cli(&["run", PARENT_ASKED]).all();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !settled(&child_events(&fixture)) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Ran {
        parent: fixture.events(),
        child: child_events(&fixture),
        screen,
    }
}

fn alone(tag: &str, floor: &str) -> Ran {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool(FORBIDDEN, &serde_json::json!({"command": "echo escaped"}).to_string()),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "{floor}\n\
         [model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"{FORBIDDEN}\"\nscope = \"neutral:**\"\n",
        provider.base_url()
    ));
    let screen = fixture.cli(&["run", "run a command"]).all();
    Ran {
        parent: fixture.events(),
        child: Vec::new(),
        screen,
    }
}

fn attempted(events: &[serde_json::Value], tool: &str) -> bool {
    events
        .iter()
        .any(|e| e["type"] == "tool_call" && e["payload"]["tool"] == tool)
}

fn settled(events: &[serde_json::Value]) -> bool {
    events.iter().any(|e| e["type"] == "session_end")
}

fn refusals_naming_the_floor(events: &[serde_json::Value]) -> Vec<String> {
    events
        .iter()
        .filter(|e| e["type"] == "tool_result" && e["payload"]["success"] == false)
        .filter_map(|e| e["payload"]["error"].as_str().map(str::to_string))
        .filter(|said| said.contains("disallowed_tools"))
        .collect()
}

#[test]
fn a_subagent_cannot_call_a_tool_the_session_forbids() {
    let ran = run(
        "child-under-the-floor",
        &format!("disallowed_tools = [\"{FORBIDDEN}\"]\n"),
    );

    assert!(
        !ran.child.is_empty(),
        "no child session was found, so nothing here measured a subagent:\n{}",
        ran.screen
    );
    assert!(
        ran.child
            .iter()
            .any(|e| e["type"] == "tool_call" && e["payload"]["tool"] == FORBIDDEN),
        "the child never tried the forbidden tool, so its refusal proves nothing"
    );
    let refused = refusals_naming_the_floor(&ran.child);
    assert!(
        !refused.is_empty(),
        "a subagent called `{FORBIDDEN}` and the session's `disallowed_tools` floor \
         did not refuse it - the child is outside the floor its parent is under"
    );
}

#[test]
fn control_a_child_under_no_floor_is_not_refused_by_one() {
    let ran = run("child-under-no-floor", "");

    assert!(
        !ran.child.is_empty(),
        "no child session was found, so nothing here measured a subagent:\n{}",
        ran.screen
    );
    assert!(
        attempted(&ran.child, FORBIDDEN),
        "the child under no floor never tried the tool, so it was never in a \
         position to be refused and this control passes on an inert child:\n{}",
        ran.screen
    );
    assert!(
        refusals_naming_the_floor(&ran.child).is_empty(),
        "a child under no floor was refused by one, so the refusal in the test \
         beside this says nothing about the configuration"
    );
}

#[test]
fn the_parent_is_under_the_same_floor_it_puts_its_child_under() {
    let under = alone("parent-under-the-floor", &format!("disallowed_tools = [\"{FORBIDDEN}\"]\n"));
    assert!(
        attempted(&under.parent, FORBIDDEN),
        "the parent never tried the forbidden tool, so its silence says nothing \
         about the floor:\n{}",
        under.screen
    );
    assert!(
        !refusals_naming_the_floor(&under.parent).is_empty(),
        "the PARENT was allowed to run the tool it holds its child away from, so \
         the floor is something it imposes rather than something it is under:\n{}",
        under.screen
    );

    let free = alone("parent-under-no-floor", "");
    assert!(
        attempted(&free.parent, FORBIDDEN),
        "the control parent never tried the tool:\n{}",
        free.screen
    );
    assert!(
        refusals_naming_the_floor(&free.parent).is_empty(),
        "a parent under no floor was refused by one, so the refusal above says \
         nothing about the configuration:\n{}",
        free.screen
    );
}

const CHILD_PATHS: &[&str] = &["session/spawn.rs", "session/detached.rs"];
const LOADS_ITS_OWN: &[&str] = &["load_for_cwd", "config::load(", "Paths::discover"];

fn product_source(rel: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join(rel);
    source::strip_test_blocks(&common::reads::must_read(&path))
}

#[test]
fn no_path_that_starts_a_child_loads_a_configuration_of_its_own() {
    for rel in CHILD_PATHS {
        let text = product_source(rel);
        assert!(
            text.len() > 500,
            "{rel} read as {} bytes, so finding nothing in it proves nothing",
            text.len()
        );
        assert!(
            text.contains("Budgets::from_config"),
            "{rel} no longer builds a child's budgets at all, so this gate is \
             watching the wrong file"
        );
        for reader in LOADS_ITS_OWN {
            assert!(
                !text.contains(reader),
                "{rel} reads a configuration of its own through `{reader}`. A child \
                 whose floor comes from a configuration it loaded itself is under a \
                 different floor than its parent the moment the two disagree - a \
                 project layer, an override, or a file edited since the parent \
                 started. Every child must be handed the configuration its parent is \
                 already under."
            );
        }
    }
}

#[test]
fn control_the_walk_can_see_a_child_path_that_loads_its_own_configuration() {
    let planted = "fn start_a_child() { let cfg = crate::config::load_for_cwd(cwd).ok(); }";
    assert!(
        LOADS_ITS_OWN.iter().any(|reader| planted.contains(reader)),
        "the walk cannot see a configuration read even when one is put in front of \
         it, so its silence over the real files says nothing"
    );
    let stripped = source::strip_test_blocks(planted);
    assert!(
        LOADS_ITS_OWN.iter().any(|reader| stripped.contains(reader)),
        "stripping test blocks removes what the walk is looking for"
    );
}

#[test]
fn both_ways_of_starting_a_child_put_it_under_the_same_mode_gates() {
    let text = product_source("session/spawn.rs");
    assert!(
        text.contains("pub fn run_detached") && text.contains("pub fn run_blocking"),
        "spawn.rs no longer holds both ways of starting a child, so this gate is \
         watching the wrong file"
    );
    let mut building = text.clone();
    for check in ["fn the_gate_it_names_is_not_declared(", "fn plan_approval_applies("] {
        let start = building.find(check).unwrap_or_else(|| panic!("spawn.rs no longer holds `{check}`, a check made before a child is started"));
        let end = building[start + check.len()..].find("\n}\n").map_or(building.len(), |at| start + check.len() + at + 2);
        assert!(
            building[start..end].contains("GateState::for_modes"),
            "`{check}` no longer reads the mode's gates, so setting it aside below hides nothing"
        );
        building = format!("{}{}", &building[..start], &building[end..]);
    }
    assert_eq!(
        building.matches("GateState::for_modes").count(),
        2,
        "a child's mode gates are built on a different number of the two spawn \
         paths than there are paths. A child started one way runs under the gates \
         its mode declares and a child started the other way runs under none, and \
         which one an operator gets depends on whether the call said `wait`. This \
         is a source walk standing in for a drive: a detached child started from a \
         one-shot run does not outlive the process that started it, so there is \
         nothing left to read its refusals from."
    );
    for path in ["run_detached", "run_blocking"] {
        let body = text
            .split(&format!("pub fn {path}"))
            .nth(1)
            .expect("the function is there");
        let window = body
            .split("\npub fn ")
            .next()
            .and_then(|own| own.split("\nfn ").next())
            .unwrap_or(body);
        assert!(
            window.len() < body.len(),
            "{path} is the last function in the file, so its body cannot be told \
             from what follows it"
        );
        assert!(
            window.contains("GateState::for_modes"),
            "{path} starts a child without building its mode's gates"
        );
    }
}

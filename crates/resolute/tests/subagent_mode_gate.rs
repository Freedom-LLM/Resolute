mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn install_mode(fixture: &Fixture, name: &str) {
    let dir = fixture.home().join("modes").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\n\
             license = \"AGPL-3.0\"\n\
             [layers]\nfull = \"full.md\"\n\
             [policy]\nenforce_gates = [\"SCOPE\", \"INTEL\", \"BUILD\"]\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("full.md"), "# The mode\n\nWork carefully.\n").unwrap();
}

struct Spawned {
    fixture: Fixture,
    screen: String,
    events: Vec<serde_json::Value>,
}

fn spawn(tag: &str, args: &str) -> Spawned {
    let fixture = Fixture::new(tag);
    install_mode(&fixture, "recon");

    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", args),
        Reply::text("REPORT: had a look."),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n",
        provider.base_url()
    ));

    let run = fixture.cli(&["run", "get a second opinion"]);
    let screen = run.all();
    let events = fixture.events();
    Spawned {
        fixture,
        screen,
        events,
    }
}

fn child_events(fixture: &Fixture) -> Vec<serde_json::Value> {
    let sessions = fixture.home().join("sessions");
    let mut dirs: Vec<std::path::PathBuf> = std::fs::read_dir(&sessions)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort_by_key(|d| {
        std::fs::metadata(d.join("events.jsonl"))
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH)
    });
    for dir in &dirs {
        let text = common::reads::absent_or_read(&dir.join("events.jsonl"));
        if text.contains("get a second opinion") {
            continue;
        }
        let events: Vec<serde_json::Value> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        if !events.is_empty() {
            return events;
        }
    }
    panic!("no child session under {}", sessions.display());
}

#[test]
fn gate_a_child_with_a_declared_mode_runs_under_that_modes_gates() {
    let spawned = spawn("subagmode", "{\"goal\":\"look around\",\"mode\":\"recon\"}");
    println!("--- screen ---\n{}", spawned.screen);

    let child = child_events(&spawned.fixture);
    let dump = serde_json::to_string(&child).unwrap();
    assert!(
        dump.contains("\"gate\":\"SCOPE\""),
        "the child ran with no gate on any event, so its declared mode brought \
         no gate enforcement: {dump}"
    );
    drop(spawned.fixture);
}

#[test]
fn gate_a_declared_starting_gate_is_where_the_child_starts() {
    let spawned = spawn(
        "subaggate",
        "{\"goal\":\"look around\",\"mode\":\"recon\",\"gate\":\"BUILD\"}",
    );
    let child = child_events(&spawned.fixture);
    let dump = serde_json::to_string(&child).unwrap();
    assert!(
        dump.contains("\"gate\":\"BUILD\""),
        "the child was told to start at BUILD and did not: {dump}"
    );
    assert!(
        !dump.contains("\"gate\":\"SCOPE\""),
        "the child started at the mode's entry gate and ignored the parameter: {dump}"
    );
    drop(spawned.fixture);
}

#[test]
fn gate_a_starting_gate_the_mode_does_not_declare_is_refused_by_name() {
    let spawned = spawn(
        "subagbadgate",
        "{\"goal\":\"look around\",\"mode\":\"recon\",\"gate\":\"ATTACK\"}",
    );
    let parent = &spawned.events;
    let result = events_of(parent, "tool_result")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "Spawn")
        .map(|e| serde_json::to_string(&e["payload"]).unwrap())
        .unwrap_or_else(|| panic!("no Spawn tool_result: {parent:#?}"));
    assert!(
        result.contains("ATTACK") && result.contains("does not declare"),
        "the parent was not told its starting gate was invalid: {result}"
    );
    assert!(
        result.contains("SCOPE") && result.contains("INTEL") && result.contains("BUILD"),
        "the refusal does not name the gates that do exist: {result}"
    );
    assert!(
        result.contains("\"success\":false") || result.contains("fatal_error"),
        "an invalid starting gate was not a failure: {result}"
    );
    drop(spawned.fixture);
}

#[test]
fn control_a_modeless_child_has_no_gates_at_all() {
    let spawned = spawn("subagmodeless", "{\"goal\":\"look around\"}");
    assert!(
        spawned.screen.contains("modeless"),
        "the operator was not told the child is modeless: {}",
        spawned.screen
    );

    let child = child_events(&spawned.fixture);
    let dump = serde_json::to_string(&child).unwrap();
    assert!(
        !dump.contains("\"gate\":\""),
        "a modeless child carries a gate: {dump}"
    );
    drop(spawned.fixture);
}

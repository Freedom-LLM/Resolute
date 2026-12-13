mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

struct Asked {
    recorded: String,
    stamped: String,
    layer: String,
    shown: String,
}

fn asked_about(tag: &str, command: impl Fn(&std::path::Path) -> String) -> Asked {
    let fixture = Fixture::new(tag);
    let outside = fixture.root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "kept outside the project\n").unwrap();
    let command = command(&outside);
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({"command": command, "timeout": 5}).to_string()),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "sandbox = false\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key-that-is-long\"\n",
        provider.base_url()
    ));
    let run = fixture.cli_stdin(&["run", "--no-setup"], "/rebel\nREBEL\nlook outside\nn\n");
    let events = fixture.events();
    assert!(
        events_of(&events, "mode_change").iter().any(|e| e["payload"]["mode"] == "rebel" && e["payload"]["action"] == "activate"),
        "the control failed: Rebel Mode was never turned on, so the unconfined question was never reached: {}",
        run.all()
    );
    let question = events_of(&events, "perm_request")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "Bash")
        .unwrap_or_else(|| panic!("`{command}` was never asked about, so nothing here is measured: {events:#?}"));
    let said = run.all();
    let shown = said
        .lines()
        .find_map(|line| line.trim().strip_prefix("Classified as: ").map(str::to_string))
        .unwrap_or_else(|| panic!("the terminal question names no class for `{command}`: {said}"));
    Asked {
        recorded: question["payload"]["action_class"].as_str().unwrap_or_default().to_string(),
        stamped: question["action_class"].as_str().unwrap_or_default().to_string(),
        layer: question["payload"]["classifier_layer"].as_str().unwrap_or_default().to_string(),
        shown,
    }
}

#[test]
fn a_read_outside_the_project_on_an_unconfined_machine_is_asked_about_as_a_read() {
    let read = asked_about("shellreadasked", |outside| format!("cat {}", outside.join("secret.txt").display()));
    assert_eq!(
        (read.recorded.as_str(), read.stamped.as_str(), read.shown.as_str()),
        ("evidence", "evidence", "evidence"),
        "the classifier decided `cat` reads (layer `{}`), and the question told the operator otherwise: event payload `{}`, event class `{}`, terminal `{}`",
        read.layer,
        read.recorded,
        read.stamped,
        read.shown
    );
}

#[test]
fn control_a_write_outside_the_project_is_still_asked_about_as_a_write() {
    let write = asked_about("shellwriteasked", |outside| {
        format!("cp {} {}", outside.join("secret.txt").display(), outside.join("copy.txt").display())
    });
    assert_eq!(
        (write.recorded.as_str(), write.stamped.as_str(), write.shown.as_str()),
        ("write", "write", "write"),
        "the control failed: a command the classifier decided writes (layer `{}`) was not asked about as a write: event payload `{}`, event class `{}`, terminal `{}`",
        write.layer,
        write.recorded,
        write.stamped,
        write.shown
    );
}

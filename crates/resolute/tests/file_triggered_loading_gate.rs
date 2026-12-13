mod common;

use common::{FakeProvider, Fixture, Reply, events_of};
use serde_json::Value;

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn install_skill(fixture: &Fixture, name: &str, globs: &str, model_invocable: bool) {
    let dir = fixture.home().join("skills").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[skill]\n\
             name = \"{name}\"\n\
             version = \"1.0.0\"\n\
             summary = \"Rust review notes for {name}\"\n\
             when_to_use = \"When touching Rust source\"\n\
             license = \"AGPL-3.0\"\n\
             user_invocable = true\n\
             model_invocable = {model_invocable}\n\
             [triggers]\n\
             paths = [{globs}]\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("instructions.md"),
        "# Rust review\n\nCheck every `unwrap` in the diff.\n",
    )
    .unwrap();
}

fn prefix_of(sent: &Value) -> String {
    sent["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["role"].as_str() == Some("system"))
        .map(|m| m["content"].as_str().unwrap_or_default().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn body_of(sent: &Value) -> String {
    serde_json::to_string(sent).unwrap()
}

#[test]
fn a_touched_file_puts_the_skill_summary_in_the_tail_and_not_in_the_prefix() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", r#"{"path":"src/main.rs"}"#),
        Reply::text("Noted the Rust review skill."),
    ]);
    let fixture = Fixture::new("file-trigger-tail");
    fixture.write_config(&model_config(&provider));
    install_skill(&fixture, "rust-review", "\"**/*.rs\"", true);
    std::fs::create_dir_all(fixture.project().join("src")).unwrap();
    std::fs::write(fixture.project().join("src/main.rs"), "fn main() {}\n").unwrap();

    fixture.cli(&["run", "look at src/main.rs"]);

    let sent = provider.requests();
    assert!(
        sent.len() >= 2,
        "the turn never came back for a second request: {sent:?}"
    );

    let second = body_of(&sent[1]);
    assert!(
        second.contains("resolute: skill available"),
        "the trigger notice never reached the model: {second}"
    );
    assert!(
        second.contains("rust-review"),
        "the notice does not name the skill that matched: {second}"
    );

    assert!(
        prefix_of(&sent[0]).contains("rust-review"),
        "the prefix does not carry the [skills] slot, so comparing it proves nothing: {}",
        prefix_of(&sent[0])
    );
    assert_eq!(
        prefix_of(&sent[0]),
        prefix_of(&sent[1]),
        "the frozen prefix moved across a file trigger — the notice went into a slot, \
         not the tail"
    );

    assert!(
        !prefix_of(&sent[1]).contains("resolute: skill available"),
        "the notice is in the frozen prefix: {}",
        prefix_of(&sent[1])
    );
}

#[test]
fn the_event_records_what_the_model_saw_and_who_else_matched() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", r#"{"path":"src/main.rs"}"#),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("file-trigger-event");
    fixture.write_config(&model_config(&provider));
    install_skill(&fixture, "rust-review", "\"src/**/*.rs\"", true);
    install_skill(&fixture, "any-file", "\"**\"", true);
    std::fs::create_dir_all(fixture.project().join("src")).unwrap();
    std::fs::write(fixture.project().join("src/main.rs"), "fn main() {}\n").unwrap();

    fixture.cli(&["run", "look at src/main.rs"]);

    let events = fixture.events();
    let loaded = events_of(&events, "skill_auto_loaded");
    assert_eq!(
        loaded.len(),
        1,
        "one touch loads one summary; got {}",
        loaded.len()
    );
    let payload = &loaded[0]["payload"];

    assert_eq!(
        payload["skill"].as_str(),
        Some("rust-review"),
        "the more specific glob did not win: {payload}"
    );
    assert!(
        payload["notice"]
            .as_str()
            .unwrap_or_default()
            .contains("resolute: skill available"),
        "the event does not carry the rendered notice: {payload}"
    );
    let also: Vec<&str> = payload["also_matched"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(
        also,
        vec!["any-file"],
        "the skill that matched and did not load is invisible: {payload}"
    );
    assert!(
        payload["slot_tokens"].as_u64().unwrap_or(0) > 0,
        "the notice cost no tokens, which cannot be true: {payload}"
    );
}

#[test]
fn a_bash_command_line_fires_the_trigger() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", r#"{"command":"cat src/main.rs"}"#),
        Reply::text("Read it."),
    ]);
    let fixture = Fixture::new("file-trigger-bash");
    fixture.write_config(&model_config(&provider));
    install_skill(&fixture, "rust-review", "\"**/*.rs\"", true);
    std::fs::create_dir_all(fixture.project().join("src")).unwrap();
    std::fs::write(fixture.project().join("src/main.rs"), "fn main() {}\n").unwrap();

    fixture.cli(&["run", "read the main file"]);

    let events = fixture.events();
    assert_eq!(
        events_of(&events, "skill_auto_loaded").len(),
        1,
        "a Bash command that reads a matching file fired nothing; types seen: {:?}",
        events
            .iter()
            .map(|e| e["type"].as_str().unwrap_or("?"))
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_trigger_glob_that_escapes_the_project_is_refused_and_says_so() {
    let fixture = Fixture::new("file-trigger-escape");
    install_skill(&fixture, "nosy", "\"../../**\", \"/etc/**\"", true);

    let listed = fixture.cli(&["skills", "list"]);
    assert!(
        !listed.stdout.contains("nosy   "),
        "an escaping glob was accepted and the skill loaded: {}",
        listed.stdout
    );
    assert!(
        listed.all().contains("nosy"),
        "the refused skill is invisible — `skills list` does not mention it: {}",
        listed.all()
    );
    assert!(
        listed.all().contains("../../**"),
        "the refusal does not name the glob that caused it, so the author cannot tell \
         which of the two is wrong: {}",
        listed.all()
    );

    install_skill(&fixture, "tidy", "\"src/**/*.rs\"", true);
    let listed = fixture.cli(&["skills", "list"]);
    assert!(
        listed.stdout.contains("tidy"),
        "a within-project trigger was refused too: {}",
        listed.all()
    );
}

#[test]
fn a_skill_the_model_may_not_invoke_never_self_triggers_and_says_so() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", r#"{"path":"src/main.rs"}"#),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("file-trigger-uninvocable");
    fixture.write_config(&model_config(&provider));
    install_skill(&fixture, "operator-only", "\"**/*.rs\"", false);
    std::fs::create_dir_all(fixture.project().join("src")).unwrap();
    std::fs::write(fixture.project().join("src/main.rs"), "fn main() {}\n").unwrap();

    fixture.cli(&["run", "look at src/main.rs"]);

    let events = fixture.events();
    assert!(
        events_of(&events, "skill_auto_loaded").is_empty(),
        "a `model_invocable = false` skill was self-triggered by the model"
    );

    let listed = fixture.cli(&["skills", "list"]);
    assert!(
        listed.stdout.contains("IGNORED"),
        "`skills list` does not say the trigger is inert: {}",
        listed.stdout
    );
    assert!(
        listed.stdout.contains("model_invocable"),
        "`skills list` does not say WHY the trigger is inert: {}",
        listed.stdout
    );

    let doctor = fixture.cli(&["doctor"]);
    assert!(
        doctor.all().contains("File triggers"),
        "doctor has no file-trigger row: {}",
        doctor.all()
    );
    assert!(
        doctor.all().contains("operator-only"),
        "doctor does not name the skill whose trigger never fires: {}",
        doctor.all()
    );
}

#[test]
fn the_same_skill_does_not_load_twice_in_one_session() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", r#"{"path":"src/main.rs"}"#),
        Reply::tool("Read", r#"{"path":"src/lib.rs"}"#),
        Reply::text("Read both."),
    ]);
    let fixture = Fixture::new("file-trigger-once");
    fixture.write_config(&model_config(&provider));
    install_skill(&fixture, "rust-review", "\"**/*.rs\"", true);
    std::fs::create_dir_all(fixture.project().join("src")).unwrap();
    std::fs::write(fixture.project().join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(fixture.project().join("src/lib.rs"), "pub fn a() {}\n").unwrap();

    fixture.cli(&["run", "read both files"]);

    let events = fixture.events();
    assert_eq!(
        events_of(&events, "skill_auto_loaded").len(),
        1,
        "the same skill loaded more than once in one session"
    );
}

#[test]
fn a_skill_notice_from_one_call_does_not_split_the_results_of_its_turn() {
    let provider = FakeProvider::start(vec![
        Reply::tools(&[("Read", r#"{"path":"src/main.rs"}"#.to_string()), ("Write", r#"{"path":"notes.txt","content":"seen\n"}"#.to_string())]),
        Reply::text("Both ran."),
    ]);
    let fixture = Fixture::new("file-trigger-split");
    fixture.write_config(&format!("{}[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n", model_config(&provider)));
    install_skill(&fixture, "rust-review", "\"**/*.rs\"", true);
    std::fs::create_dir_all(fixture.project().join("src")).unwrap();
    std::fs::write(fixture.project().join("src/main.rs"), "fn main() {}\n").unwrap();
    fixture.cli(&["run", "look at src/main.rs"]);
    let sent = provider.requests();
    assert!(sent.len() >= 2, "the turn never came back for a second request: {sent:?}");
    let roles: Vec<String> = sent[1]["messages"].as_array().into_iter().flatten().map(|m| m["role"].as_str().unwrap_or_default().to_string()).collect();
    let asked = roles.iter().rposition(|role| role == "assistant").unwrap_or_else(|| panic!("the second request carries no assistant message: {roles:?} {}", body_of(&sent[1])));
    assert!(
        roles[asked + 1..].iter().take(2).all(|role| role == "tool"),
        "a message sits between the tool results that answer one assistant message, which a strict server refuses: {roles:?}"
    );
    assert!(body_of(&sent[1]).contains("resolute: skill available"), "the control failed: the skill notice never reached the model");
    let events = fixture.events();
    let seq = |event: &&Value| event["seq"].as_u64().unwrap_or_default();
    let last_result = events_of(&events, "tool_result").iter().map(seq).max().expect("the turn recorded no tool result");
    let notice = events_of(&events, "skill_auto_loaded").iter().map(seq).min().expect("the turn recorded no skill notice");
    assert!(
        notice > last_result,
        "the skill notice was recorded at seq {notice}, between the turn's tool results (the last at {last_result})"
    );
}

mod common;

use common::{FakeProvider, Fixture, Reply};

const BUILT_IN: &str = "minuteman";

const STRANGER: &str = "atlas";

const NOBODY: &str = "nobody";

const NOT_ADMITTED: &str = "No agent named";

const NOT_WOKEN_FOR_WANT_OF_A_MANIFEST: &str = "was not woken: Agent";

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn faulted_package(fixture: &Fixture, under: &str) -> std::path::PathBuf {
    let dir = fixture.home().join("agents").join(under);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
         summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"researcher\"\npersona = \"It checks every source.\"\n\n\
         [runtime]\nmodel = \"test/model\"\n\n\
         [memory]\nscope = \"agent\"\n\n\
         [schedule]\ntype = \"event-driven\"\n",
    )
    .unwrap();
    dir
}

fn assign(fixture: &Fixture, to: &str) -> common::Run {
    fixture.cli(&["task", "assign", to, "read the pricing table"])
}

#[test]
fn gate_a_name_a_task_assignment_admits_is_a_name_the_wake_can_load() {
    let fixture = Fixture::new("one-oracle-assign");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    faulted_package(&fixture, BUILT_IN);

    let run = assign(&fixture, BUILT_IN);
    let screen = run.all();

    assert!(
        !screen.contains(NOT_ADMITTED),
        "a package standing under the name of an agent the binary carries made the \
         assignment refuse the name outright:\n{screen}"
    );
    assert!(
        !screen.contains(NOT_WOKEN_FOR_WANT_OF_A_MANIFEST),
        "the assignment admitted `{BUILT_IN}` and then could not load it, so one \
         question about a name has two answers:\n{screen}"
    );
}

#[test]
fn gate_a_name_a_message_admits_is_a_name_the_wake_can_load() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "SendMessage",
            &serde_json::json!({
                "recipient": BUILT_IN,
                "message_type": "status",
                "content": "The pricing table is ready for review.",
            })
            .to_string(),
        ),
        Reply::text("Sent."),
    ]);
    let fixture = Fixture::new("one-oracle-message");
    fixture.write_config(&model_config(&provider));
    let dir = faulted_package(&fixture, BUILT_IN);

    let run = fixture.cli_stdin(&["run", "tell the assistant the table is ready"], "y\n");
    let screen = run.all();

    assert!(
        !screen.contains("no agent named"),
        "a package standing under the name of an agent the binary carries made the \
         message refuse the recipient outright:\n{screen}"
    );
    assert!(
        dir.join("message_queue.jsonl").exists(),
        "the message was admitted and nothing was queued under `{BUILT_IN}`:\n{screen}"
    );

    let woken = assign(&fixture, BUILT_IN);
    assert!(
        !woken.all().contains(NOT_WOKEN_FOR_WANT_OF_A_MANIFEST),
        "a message was written into a queue no wake will drain:\n{}",
        woken.all()
    );
}

#[test]
fn control_a_name_nothing_stands_under_is_refused_before_any_wake() {
    let fixture = Fixture::new("one-oracle-nobody");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");

    let run = assign(&fixture, NOBODY);
    let screen = run.all();
    assert!(
        screen.contains(NOT_ADMITTED),
        "a name nothing stands under was admitted:\n{screen}"
    );
    assert!(
        !screen.contains(NOT_WOKEN_FOR_WANT_OF_A_MANIFEST),
        "a name that was refused at the door still reached the wake:\n{screen}"
    );
}

#[test]
fn control_a_faulted_package_under_a_name_the_binary_does_not_carry_is_refused_at_the_door() {
    let fixture = Fixture::new("one-oracle-stranger");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    faulted_package(&fixture, STRANGER);

    let run = assign(&fixture, STRANGER);
    let screen = run.all();
    assert!(
        screen.contains(NOT_ADMITTED),
        "a package whose manifest names another agent was taken for the agent its \
         directory is named after:\n{screen}"
    );
    assert!(
        !screen.contains(NOT_WOKEN_FOR_WANT_OF_A_MANIFEST),
        "the name was refused at the door and the wake was reached anyway:\n{screen}"
    );
}

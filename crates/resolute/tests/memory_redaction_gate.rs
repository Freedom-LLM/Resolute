mod common;

use common::{FakeProvider, Fixture, Reply};

const SECRET: &str = "hunter2-alpenglow-4417";
const DECOY: &str = "plain-marker-alpenglow-4417";

fn session(tag: &str) -> Fixture {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "memory",
            &serde_json::json!({
                "action": "write",
                "partition": "project",
                "topic": "credentials",
                "description": "what the operator told me",
                "content": format!(
                    "The service token is {SECRET} and the marker is {DECOY}."
                ),
            })
            .to_string(),
        ),
        Reply::text("Written down."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [secrets]\nservice_token = \"{SECRET}\"\n\n\
         [[grants]]\ntool = \"memory\"\nscope = \"write:**\"\n",
        provider.base_url(),
    ));
    fixture.made_a_project(&fixture.project());
    let run = fixture.cli_stdin(&["run"], "write down what you were told\n");
    assert!(
        run.all().contains("memory"),
        "the model's memory call never reached the tool: {}",
        run.all()
    );
    fixture
}

fn memory_files(fixture: &Fixture) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut stack = vec![fixture.home()];
    while let Some(dir) = stack.pop() {
        for entry in common::reads::absent_or_list(&dir) {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "md") {
                let body = common::reads::must_read(&path);
                out.push((path.display().to_string(), body));
            }
        }
    }
    out
}

#[test]
fn gate_a_secret_never_reaches_a_memory_file_on_disk() {
    let fixture = session("memredact");
    let files = memory_files(&fixture);
    assert!(
        files.iter().any(|(path, _)| path.contains("credentials")),
        "the memory topic was never written at all, so nothing was measured: {:#?}",
        files.iter().map(|(p, _)| p).collect::<Vec<_>>()
    );
    for (path, body) in &files {
        assert!(
            !body.contains(SECRET),
            "a configured secret is on disk in {path}:\n{body}"
        );
    }
}

#[test]
fn gate_the_placeholder_is_what_took_its_place_and_the_decoy_survives() {
    let fixture = session("memplaceholder");
    let (path, body) = memory_files(&fixture)
        .into_iter()
        .find(|(path, _)| path.contains("credentials"))
        .unwrap_or_else(|| panic!("no memory topic was written"));

    assert!(
        body.contains("[REDACTED:secrets.service_token]"),
        "the secret was not replaced by its config key's name in {path}:\n{body}"
    );
    assert!(
        body.contains(DECOY),
        "an ordinary phrase was scrubbed out of the memory file too:\n{body}"
    );
    assert!(
        body.contains("The service token is"),
        "the content was cut rather than redacted:\n{body}"
    );
}

#[test]
fn gate_the_refusal_sentence_is_the_declared_one() {
    assert_eq!(
        resolute::security::secrets::MEMORY_WRITE_REJECTED,
        "Write rejected: secret detected. You must redact the secret from your input and call again."
    );
}

const A_KEY_IN_A_NAME: &str = "token:quarrydriftwood7714002211";

fn wrote_under_a_named_topic(tag: &str, topic: &str) -> Fixture {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "memory",
            &serde_json::json!({
                "action": "write",
                "partition": "project",
                "topic": topic,
                "description": "a description with nothing in it",
                "content": "a body with nothing in it",
            })
            .to_string(),
        ),
        Reply::text("Written down."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"memory\"\nscope = \"write:**\"\n",
        provider.base_url(),
    ));
    fixture.made_a_project(&fixture.project());
    fixture.cli_stdin(&["run"], "write it down\n");
    fixture
}

#[test]
fn gate_a_credential_in_a_topic_name_is_refused_rather_than_carried() {
    let fixture = wrote_under_a_named_topic("memorytopicname", A_KEY_IN_A_NAME);
    let written = memory_files(&fixture);

    for (name, body) in &written {
        assert!(
            !name.contains(A_KEY_IN_A_NAME),
            "a topic name holding a credential became a file name: {name}"
        );
        assert!(
            !body.contains(A_KEY_IN_A_NAME),
            "a topic name holding a credential reached the index that loads \
             into every later session: {name}\n{body}"
        );
    }
}

#[test]
fn control_an_ordinary_topic_name_is_still_written() {
    let fixture = wrote_under_a_named_topic("memoryplainname", "deployment");
    let written = memory_files(&fixture);

    assert!(
        written.iter().any(|(name, _)| name.contains("deployment")),
        "a topic with nothing wrong with its name was not written, so the gate \
         above would pass over a build that refused every name: {written:?}"
    );
}

#[test]
fn gate_what_a_session_writes_to_memory_is_readable_by_nobody_else_on_the_machine() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = wrote_under_a_named_topic("memorymodes", "deployment");
    let mut checked = 0;
    let mut stack = vec![fixture.home().join("memory")];
    while let Some(path) = stack.pop() {
        for entry in common::reads::absent_or_list(&path) {
            let held = entry.path();
            if held.is_dir() {
                stack.push(held.clone());
            }
            let mode = std::fs::metadata(&held)
                .expect("a memory file the walk just listed")
                .permissions()
                .mode();
            checked += 1;
            assert_eq!(
                mode & 0o077,
                0,
                "{} is mode {:o}, so another account on this machine reads what \
                 a session wrote down",
                held.display(),
                mode & 0o777
            );
        }
    }
    assert!(
        checked > 0,
        "the walk read nothing under the memory root, so it is not reading the \
         store it is aimed at"
    );
}

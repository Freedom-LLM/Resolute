mod common;

use common::{FakeProvider, Fixture, Reply};

fn tool_text(request: &serde_json::Value) -> String {
    request["messages"]
        .as_array()
        .map(|messages| {
            messages
                .iter()
                .filter(|m| m["role"] == "tool")
                .map(|m| m["content"].as_str().unwrap_or_default().to_string())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

#[test]
fn a_blocked_shell_command_tells_the_model_the_reason_and_the_owner_the_way_past() {
    let fixture = Fixture::new("hookblock-model");
    let path = fixture.root.join("guard.py");
    std::fs::write(
        &path,
        "import sys\nfor line in sys.stdin:\n    \
         sys.stdout.write('{\"response\":\"block\",\"reason\":\"builds run only from the release branch\"}' \
         + chr(10)); sys.stdout.flush()\n",
    )
    .unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"echo building\"}"),
        Reply::text("It was refused."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [hooks.custom]\nguard = {{ event = \"pre_bash_command\", command = \"python3 {}\", scope = \"project\" }}\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:**\"\n",
        provider.base_url(),
        path.display()
    ));
    let screen = fixture.cli_stdin(&["run", "build it"], "").all();
    let sent = provider.requests();
    assert!(sent.len() >= 2, "the control failed: the refusal never went back to the model:\n{screen}");
    let told = tool_text(&sent[1]);
    assert!(told.contains("builds run only from the release branch"), "the model was not told why it was stopped: {told}");
    assert!(
        !told.contains("hooks.custom") && !told.contains("Turn it off"),
        "the model was told how to switch off the hook that stopped it: {told}"
    );
    assert!(
        screen.contains("hooks.custom") && screen.contains("\"Hooks\""),
        "the owner was not shown the way past the hook and the manual section:\n{screen}"
    );
}

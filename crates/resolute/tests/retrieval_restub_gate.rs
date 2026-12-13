mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn install_model(fixture: &Fixture) {
    let dir = fixture.home().join("models").join("test_model");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.toml"),
        "[model]\nid = \"test/model\"\nname = \"test\"\nbackend = \"openai_compat\"\n\
         license_class = \"open_weights\"\n\n\
         [connection]\nconfig_key = \"testprov\"\n\n\
         [context]\nwindow = 128000\n\n\
         [capabilities]\ninstruction_tier = \"high\"\n",
    )
    .unwrap();
}

fn medium_document(fixture: &Fixture, name: &str, marker: &str) -> std::path::PathBuf {
    let path = fixture.project().join(name);
    let mut body = format!("# {name}\n\n");
    let mut line = 0;
    while body.len() < 5_000 {
        body.push_str(&format!("Line {line}: the marker-word {marker} is here.\n"));
        line += 1;
    }
    assert!(body.len() > 4_096 && body.len() < 8_192, "{}", body.len());
    std::fs::write(&path, &body).unwrap();
    path
}

fn tool_message(sent: &serde_json::Value) -> String {
    sent["messages"]
        .as_array()
        .map(|messages| {
            messages
                .iter()
                .filter(|m| m["role"].as_str() == Some("tool"))
                .map(|m| m["content"].as_str().unwrap_or_default().to_string())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

const READ_AFTER_THE_FIRST_TASK: u64 = 5;

#[test]
fn gate_a_retrieved_result_re_stubs_under_the_content_seq_not_the_retrieval() {
    let fixture = Fixture::new("restub");
    install_model(&fixture);
    let path = medium_document(&fixture, "alpha.md", "cinnabar");
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", path.display())),
        common::retrieve_after_the_first_task(&fixture, READ_AFTER_THE_FIRST_TASK),
        Reply::text_at_tokens("First done.", 100_000),
        Reply::text("Second done."),
    ]);
    fixture.write_config(&model_config(&provider));

    let run = fixture.cli_stdin(&["run", "read it and pull it back"], "carry on\n");
    let read_seq = common::first_task_seq_under(&fixture.home()) + READ_AFTER_THE_FIRST_TASK;
    let screen = run.all();
    assert!(screen.contains("Second done."), "{screen}");

    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    assert_eq!(
        (
            results[0]["seq"].as_u64(),
            results[0]["payload"]["tool"].as_str()
        ),
        (Some(read_seq), Some("Read")),
        "the Read result is not where this gate expects it"
    );
    let retrieve_seq = results[1]["seq"].as_u64().expect("the Retrieve result");
    assert_eq!(results[1]["payload"]["tool"].as_str(), Some("Retrieve"));

    let sent = provider.requests();
    let after = tool_message(&sent[3]);

    assert!(
        !after.contains("cinnabar"),
        "the retrieved content is still in the tail after the boundary, so it \
         accumulates exactly as it must not:\n{after}"
    );
    assert!(
        after.contains("- pruned, retrievable]"),
        "no boundary stub in the window at all:\n{after}"
    );

    assert!(
        after.contains(&format!("[seq {read_seq}:")),
        "the re-stub does not point at the content:\n{after}"
    );
    assert!(
        !after.contains(&format!("[seq {retrieve_seq}: Retrieve")),
        "the retrieved content re-stubbed under the retrieval's own seq, so the \
         agent is holding a pointer to a pointer and the stub line names no \
         document:\n{after}"
    );

    println!("--- the tail after the boundary ---\n{after}");
}

#[test]
fn gate_after_a_fresh_rerun_the_stub_points_at_the_rerun() {
    let fixture = Fixture::new("restubrr");
    install_model(&fixture);
    let path = medium_document(&fixture, "alpha.md", "cinnabar");
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", path.display())),
        Reply::tool(
            "Write",
            &serde_json::json!({
                "path": path.display().to_string(),
                "content": "# alpha.md\n\nthe marker-word orpiment replaced it\n",
            })
            .to_string(),
        ),
        common::retrieve_after_the_first_task(&fixture, READ_AFTER_THE_FIRST_TASK),
        Reply::text_at_tokens("First done.", 100_000),
        Reply::text("Second done."),
    ]);
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n\
         [[grants]]\ntool = \"Read\"\nscope = \"evidence:./**\"\n",
        model_config(&provider)
    ));

    let run = fixture.cli_stdin(&["run", "read it, change it, pull it back"], "carry on\n");
    let screen = run.all();
    assert!(screen.contains("Second done."), "{screen}");

    let events = fixture.events();
    let retrieved = events_of(&events, "stub_retrieved");
    let one = retrieved
        .first()
        .unwrap_or_else(|| panic!("no retrieval was logged: {events:#?}"));
    assert_eq!(
        one["payload"]["verdict"].as_str(),
        Some("fresh_rerun"),
        "the retrieval was not a re-run, so this gate is the other case: {:#?}",
        one["payload"]
    );
    let rerun_seq = one["payload"]["rerun_seq"]
        .as_u64()
        .unwrap_or_else(|| panic!("no rerun_seq on the retrieval: {:#?}", one["payload"]));

    let sent = provider.requests();
    let after = tool_message(&sent[4]);

    let stubs: Vec<&str> = after.lines().filter(|l| l.starts_with("[seq ")).collect();
    let retrieval_stub = stubs
        .last()
        .unwrap_or_else(|| panic!("no stub lines at all:\n{after}"));
    assert!(
        retrieval_stub.starts_with(&format!("[seq {rerun_seq}:")),
        "the retrieval re-stubbed as `{retrieval_stub}`, not under the re-run's \
         seq {rerun_seq} — so the agent's pointer leads back to the stale bytes \
         the re-run replaced. All stubs:\n{stubs:#?}"
    );
    assert!(
        retrieval_stub.contains("Read"),
        "the re-stub still names `Retrieve`, which tells the agent nothing \
         about which document went: {retrieval_stub}"
    );
    println!("--- the tail after the boundary ---\n{after}");
}

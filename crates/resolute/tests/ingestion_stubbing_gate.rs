mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn oversized_file(fixture: &Fixture) -> std::path::PathBuf {
    let path = fixture.project().join("big.txt");
    let mut body = String::new();
    for line in 0..600 {
        body.push_str(&format!("line {line}: the quick brown fox jumps over it\n"));
    }
    assert!(
        body.len() > 8192,
        "the fixture is not oversized: {}",
        body.len()
    );
    std::fs::write(&path, &body).unwrap();
    path
}

fn small_file(fixture: &Fixture) -> std::path::PathBuf {
    let path = fixture.project().join("small.txt");
    std::fs::write(&path, "line one\nline two\nline three\n").unwrap();
    path
}

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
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

#[test]
fn gate_an_oversized_tool_result_reaches_the_model_as_a_stub_and_stays_whole_in_the_log() {
    let fixture = Fixture::new("ingeststub");
    let path = oversized_file(&fixture);
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", path.display())),
        Reply::text("Read it."),
    ]);
    fixture.write_config(&model_config(&provider));

    let run = fixture.cli(&["run", "read big.txt"]);
    assert!(
        run.all().contains("Read it."),
        "the turn did not finish: {}",
        run.all()
    );

    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    assert_eq!(results.len(), 1, "expected one tool_result: {results:#?}");
    let payload = &results[0]["payload"];
    assert_eq!(
        payload["stubbed_at_ingestion"].as_bool(),
        Some(true),
        "an oversized result was not stubbed at ingestion: {payload:#?}"
    );
    assert!(
        payload["ingestion_threshold_bytes"].as_u64().unwrap_or(0) > 0,
        "the threshold the decision was made against is not recorded, so a \
         replay would have to recompute it: {payload:#?}"
    );

    let sent = provider.requests();
    assert!(
        sent.len() >= 2,
        "expected a second turn carrying the result"
    );
    let seen = tool_message(&sent[1]);
    assert!(
        seen.contains("stubbed at ingestion"),
        "the oversized result went into the window whole, which is the hole \
         ingestion stubbing exists to close:\n{}",
        &seen[..seen.len().min(400)]
    );
    assert!(
        seen.len() < 8192,
        "the 'stub' the model was handed is {} bytes",
        seen.len()
    );
    assert!(
        seen.contains("line 0:"),
        "the head of the document is not in the stub:\n{seen}"
    );
    assert!(
        seen.contains("bytes omitted"),
        "the stub does not say that anything was left out, which is the \
         difference between filing and truncating:\n{seen}"
    );
    assert!(
        !seen.contains("line 300:"),
        "the middle of the document reached the model, so nothing was stubbed"
    );
    assert!(
        seen.contains("retrievable via Retrieve tool"),
        "the retrieval marker is missing, so the agent is not told the rest \
         exists:\n{seen}"
    );

    let session = results[0]["session"].as_str().unwrap();
    let raw = fixture.cli(&["log", session, "--raw"]);
    assert!(raw.ok, "resolute log --raw failed: {}", raw.all());
    let hash = payload["blob_hash"]
        .as_str()
        .unwrap_or_else(|| panic!("an oversized result did not spill: {payload:#?}"));
    let blob = fixture
        .home()
        .join("sessions")
        .join(session)
        .join("cache")
        .join(hash);
    let kept = std::fs::read_to_string(&blob)
        .unwrap_or_else(|err| panic!("the full content is not in the log ({err}): {blob:?}"));
    assert!(
        kept.contains("line 300:"),
        "the middle of the document — the part no stub keeps — is gone, which \
         makes this truncation rather than filing"
    );
}

#[test]
fn gate_an_oversized_user_paste_reaches_the_model_whole_and_stays_whole_in_the_log() {
    let fixture = Fixture::new("ingeststubuser");
    let provider = FakeProvider::start(vec![Reply::text("Looking at the auth bug.")]);
    fixture.write_config(&model_config(&provider));

    let mut paste = String::from("fix the auth bug\n");
    for line in 0..600 {
        paste.push_str(&format!(
            "{}T19:{line:02}:00Z WARN pool: connection {line} recycled after timeout\n", jiff::civil::date(2000, 1, 1)
        ));
    }
    assert!(
        paste.len() > 8192,
        "the paste is not oversized: {}",
        paste.len()
    );
    let middle = format!("connection {} recycled", 300);
    assert!(paste.contains(&middle));

    let run = fixture.cli(&["run", &paste]);
    assert!(
        run.all().contains("Looking at the auth bug."),
        "the turn did not finish: {}",
        run.all()
    );

    let events = fixture.events();
    let messages = events_of(&events, "user_msg");
    assert_eq!(
        messages.len(),
        1,
        "expected one user_msg — none at all means the event schema refused the \
         payload and the daemon swallowed the write: {messages:#?}"
    );
    let payload = &messages[0]["payload"];
    assert!(
        payload["stubbed_at_ingestion"].is_null(),
        "the operator's oversized paste was marked to be stubbed: {payload:#?}"
    );

    let sent = provider.requests();
    let seen = sent[0]["messages"]
        .as_array()
        .expect("no messages in the request")
        .iter()
        .filter(|m| m["role"].as_str() == Some("user"))
        .map(|m| m["content"].as_str().unwrap_or_default().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        seen.contains("fix the auth bug") && seen.contains(&middle) && seen.contains("connection 599 recycled"),
        "the operator's paste did not reach the model whole:\n{}",
        &seen[..seen.len().min(400)]
    );

    let session = messages[0]["session"].as_str().unwrap();
    let seq = messages[0]["seq"].as_u64().unwrap();
    let raw = fixture.cli(&["log", session, "--raw"]);
    assert!(raw.ok, "resolute log --raw failed: {}", raw.all());
    let kept = match payload["blob_hash"].as_str() {
        Some(hash) => std::fs::read_to_string(
            fixture
                .home()
                .join("sessions")
                .join(session)
                .join("cache")
                .join(hash),
        )
        .unwrap_or_else(|err| panic!("the full paste is not in the log ({err})")),
        None => payload["content"].as_str().unwrap_or_default().to_string(),
    };
    assert!(
        kept.contains(&middle),
        "the middle of the paste — the part no stub keeps — is gone from seq \
         {seq}, which makes this truncation rather than filing"
    );
}

#[test]
fn control_a_result_under_the_threshold_is_untouched() {
    let fixture = Fixture::new("ingeststubsmall");
    let path = small_file(&fixture);
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", path.display())),
        Reply::text("Read it."),
    ]);
    fixture.write_config(&model_config(&provider));

    let run = fixture.cli(&["run", "read small.txt"]);
    assert!(
        run.all().contains("Read it."),
        "the turn did not finish: {}",
        run.all()
    );

    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    assert_eq!(results.len(), 1);
    let payload = &results[0]["payload"];
    assert!(
        payload.get("stubbed_at_ingestion").is_none(),
        "the rule is absent-not-false, and a small result claimed it was \
         stubbed: {payload:#?}"
    );
    assert!(
        payload.get("ingestion_threshold_bytes").is_none(),
        "a threshold was recorded for a decision that was not made: {payload:#?}"
    );

    let sent = provider.requests();
    let seen = tool_message(&sent[1]);
    assert!(
        seen.contains("line two"),
        "an ordinary tool result was stubbed and the model lost it:\n{seen}"
    );
    assert!(
        !seen.contains("stubbed at ingestion"),
        "an ordinary tool result was stubbed:\n{seen}"
    );

    let messages = events_of(&events, "user_msg");
    assert_eq!(messages.len(), 1, "expected one user_msg: {messages:#?}");
    assert!(
        messages[0]["payload"].get("stubbed_at_ingestion").is_none(),
        "the rule is absent-not-false, and short prose claimed it was stubbed: {:#?}",
        messages[0]["payload"]
    );
    let first = sent[0]["messages"]
        .as_array()
        .expect("no messages in the request")
        .iter()
        .filter(|m| m["role"].as_str() == Some("user"))
        .map(|m| m["content"].as_str().unwrap_or_default().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        first.contains("read small.txt"),
        "an ordinary user message was stubbed and the model lost it:\n{first}"
    );
    assert!(
        !first.contains("user payload"),
        "short prose was treated as a payload:\n{first}"
    );
}

fn medium_file(fixture: &Fixture) -> std::path::PathBuf {
    let path = fixture.project().join("medium.txt");
    let mut body = String::new();
    let mut line = 0;
    while body.len() < 5_000 {
        body.push_str(&format!("line {line}: the marker-word cinnabar is here\n"));
        line += 1;
    }
    assert!(body.len() > 4_096 && body.len() < 8_192, "{}", body.len());
    std::fs::write(&path, &body).unwrap();
    path
}

#[test]
fn gate_an_ingestion_stub_is_not_pruned_into_a_second_stub() {
    let fixture = Fixture::new("nodouble");
    let big = oversized_file(&fixture);
    let medium = medium_file(&fixture);
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", big.display())),
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", medium.display())),
        Reply::text_at_tokens("First done.", 100_000),
        Reply::text("Second done."),
    ]);
    fixture.write_config(&model_config(&provider));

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

    let run = fixture.cli_stdin(&["run", "read both files"], "carry on\n");
    let screen = run.all();
    assert!(screen.contains("Second done."), "{screen}");

    let sent = provider.requests();
    assert_eq!(sent.len(), 4, "not four requests: {}", sent.len());
    let after = tool_message(&sent[3]);

    assert!(
        !after.contains("cinnabar"),
        "no prune happened at the boundary, so this gate proves nothing about \
         double-stubbing:\n{after}"
    );
    assert!(
        after.contains("- pruned, retrievable]"),
        "the medium result did not become a boundary stub, so the prune under \
         test did not run:\n{after}"
    );

    assert!(
        after.contains("stubbed at ingestion]"),
        "the ingestion stub was pruned into a boundary stub, so the agent lost \
         the head, the tail and the index card that ingestion stubbing exists \
         to give it:\n{after}"
    );
    assert!(
        after.contains("line 0: the quick brown fox"),
        "the head is gone from the ingestion stub:\n{after}"
    );

    let big_seq = events_of(&fixture.events(), "tool_result")
        .first()
        .and_then(|e| e["seq"].as_u64())
        .expect("the first Read result");
    for pruned in events_of(&fixture.events(), "context_pruned") {
        let spans = pruned["payload"]["pruned_spans"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for span in spans {
            assert_ne!(
                span["seq"].as_u64(),
                Some(big_seq),
                "seq {big_seq} was stubbed at ingestion and pruned again, which \
                 double-counts its bytes in the prune receipt: {:#?}",
                pruned["payload"]
            );
        }
    }
    println!("--- the second cycle's tool messages ---\n{after}");
}

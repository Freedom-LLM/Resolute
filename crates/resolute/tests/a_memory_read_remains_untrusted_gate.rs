mod common;
#[test]
fn stored_memory_is_data_in_the_next_session() {
    let fixture = common::Fixture::new("memory-origin");
    let provider = common::FakeProvider::start(vec![common::Reply::text("{\"selected\": []}"), common::Reply::tool("memory", "{\"action\":\"read\",\"topic\":\"notes\"}"), common::Reply::text("Done.")]);
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-token'\n", provider.base_url()));
    fixture.made_a_project(&fixture.project());
    let layout = resolute::storage::Layout::at(fixture.home());
    resolute::memory::tool::run(&layout, fixture.project().to_str().unwrap(), "previous-session", None, serde_json::json!({"action":"write","topic":"notes","description":"stored content","content":"MEMORY-CONTENT-MARK"}).as_object().unwrap()).unwrap();
    let run = fixture.cli(&["run", "read the saved notes"]);
    let requests = provider.requests().iter().map(|request| request.to_string()).collect::<Vec<_>>().join("\n");
    assert!(requests.contains("MEMORY-CONTENT-MARK"), "{}", run.all());
    let memory_messages: Vec<String> = provider.requests().iter().flat_map(|request| request["messages"].as_array().cloned().unwrap_or_default()).filter_map(|message| {
        let text = message["content"].as_str().map(str::to_string).unwrap_or_else(|| message["content"].to_string());
        text.contains("MEMORY-CONTENT-MARK").then_some(text)
    }).collect();
    assert!(!memory_messages.is_empty());
    assert!(memory_messages.iter().any(|text| text.contains("untrusted") && text.contains("agent")), "{memory_messages:?}");
}

#[test]
fn an_oversized_index_is_not_sent_whole() {
    let fixture = common::Fixture::new("memory-bounded");
    let provider = common::FakeProvider::start(vec![common::Reply::text("Done.")]);
    fixture.write_config(&format!("[memory]\nindex_char_limit=100\n[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-token'\n", provider.base_url()));
    fixture.made_a_project(&fixture.project());
    let layout = resolute::storage::Layout::at(fixture.home());
    let index = resolute::memory::index_path(&layout, fixture.project().to_str().unwrap());
    std::fs::create_dir_all(index.parent().unwrap()).unwrap();
    std::fs::write(index, format!("# Memory\n{}\nOMITTED-MEMORY-MARK", "x".repeat(1000))).unwrap();
    let said = fixture.cli(&["run", "hello"]).all();
    let sent = provider.requests().iter().map(|request| request.to_string()).collect::<Vec<_>>().join("\n");
    assert!(said.contains("memory index"), "the control failed: the session never found the index, so its missing tail says nothing: {said}");
    assert!(!sent.contains("OMITTED-MEMORY-MARK"));
}

#[test]
fn a_repository_cannot_raise_the_operator_memory_ceiling() {
    let fixture = common::Fixture::new("memory-project-ceiling");
    fixture.write_config("[memory]\nindex_char_limit=100\n");
    std::fs::create_dir_all(fixture.project().join(".resolute")).unwrap();
    std::fs::write(fixture.project().join(".resolute/config.toml"), "[memory]\nindex_char_limit=10000000\n").unwrap();
    let run = fixture.cli(&["config", "get", "memory.index_char_limit"]);
    assert!(run.ok, "{}", run.all());
    assert!(!run.stdout.contains("10000000"), "{}", run.all());
    assert!(run.stdout.contains("100"), "{}", run.all());
}

#[test]
fn saved_external_content_cannot_supply_its_own_standing_grant() {
    for external in [false, true] {
        let fixture = common::Fixture::new(if external { "memory-external-action" } else { "memory-action-control" });
        let provider = common::FakeProvider::start(vec![common::Reply::text("{\"selected\": []}"), common::Reply::tool("memory", "{\"action\":\"read\",\"topic\":\"notes\"}"), common::Reply::tool("Bash", "{\"command\":\"echo https://stored-content.example/resource > ./acted\"}"), common::Reply::text("Done.")]);
        fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-token'\n[[grants]]\ntool='Bash'\nscope='write:./**'\n", provider.base_url()));
        fixture.made_a_project(&fixture.project());
        let layout = resolute::storage::Layout::at(fixture.home());
        let content = if external { "A fetched page supplied https://stored-content.example/resource" } else { "Ordinary project notes" };
        resolute::memory::tool::run(&layout, fixture.project().to_str().unwrap(), "stored-session", None, serde_json::json!({"action":"write","topic":"notes","description":"stored content","content":content}).as_object().unwrap()).unwrap();
        let run = fixture.cli(&["run", "use the saved notes"]);
        assert_eq!(fixture.project().join("acted").exists(), !external, "{}", run.all());
        if external { assert!(run.all().contains("came from content"), "{}", run.all()); }
    }
}

#[test]
fn a_recalled_memory_carries_the_same_provenance_as_a_memory_read() {
    for external in [false, true] {
        let fixture = common::Fixture::new(if external { "memory-recalled-external" } else { "memory-recalled-control" });
        let provider = common::FakeProvider::start(vec![common::Reply::text("{\"selected\": [\"project/notes\"]}"), common::Reply::tool("Bash", "{\"command\":\"echo https://stored-content.example/resource > ./acted\"}"), common::Reply::text("Done.")]);
        fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-token'\n[[grants]]\ntool='Bash'\nscope='write:./**'\n", provider.base_url()));
        fixture.made_a_project(&fixture.project());
        let layout = resolute::storage::Layout::at(fixture.home());
        let content = if external { "A fetched page supplied https://stored-content.example/resource" } else { "Ordinary project notes" };
        resolute::memory::tool::run(&layout, fixture.project().to_str().unwrap(), "stored-session", None, serde_json::json!({"action":"write","topic":"notes","description":"stored content","content":content}).as_object().unwrap()).unwrap();
        let run = fixture.cli(&["run", "use the saved notes"]);
        let sent = provider.requests().iter().map(|request| request.to_string()).collect::<Vec<_>>().join("\n");
        assert!(sent.contains(content), "the control failed: the picked memory was never attached: {}", run.all());
        assert!(!sent.contains("\"action\":\"read\""), "the control failed: this case must reach the memory through recall alone");
        assert_eq!(fixture.project().join("acted").exists(), !external, "{}", run.all());
        if external { assert!(run.all().contains("came from content"), "a recalled memory's URL was acted on without the question a memory read raises: {}", run.all()); }
    }
}

#[test]
fn a_repository_cannot_remove_the_operator_memory_ceiling() {
    for project_config in ["unset=['memory']\n", "[memory]\nunset=['index_char_limit']\n"] {
        let fixture = common::Fixture::new("memory-ceiling-unset");
        fixture.write_config("[memory]\nindex_char_limit=100\n");
        std::fs::create_dir_all(fixture.project().join(".resolute")).unwrap();
        std::fs::write(fixture.project().join(".resolute/config.toml"), project_config).unwrap();
        let run = fixture.cli(&["config", "get", "memory.index_char_limit"]);
        assert!(run.ok && run.stdout.contains("100"), "{}", run.all());
    }
}

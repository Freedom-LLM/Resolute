mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

use common::{FakeProvider, Fixture, Reply};

const READ_AFTER_THE_FIRST_TASK: u64 = 5;

#[test]
fn a_span_pin_keeps_only_the_lines_that_were_retrieved() {
    if let Some(reason) = enforcement::scratch_short_of(1024 * 1024) {
        enforcement::stood_down(
            "retrieved span pin fixtures",
            Some(&reason),
            "cargo test --test retrieved_spans_share_the_pin_window_gate after the operator frees scratch space",
        );
        return;
    }
    let fixture = Fixture::new("retrieved-span-pin");
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", "{\"path\":\"working-set.txt\"}"),
        common::retrieve_after_the_first_task_with(&fixture, READ_AFTER_THE_FIRST_TASK, ",\"mode\":\"span\",\"from_line\":2,\"lines\":1"),
        common::retrieve_after_the_first_task_with(&fixture, READ_AFTER_THE_FIRST_TASK, ",\"mode\":\"span\",\"from_line\":2,\"lines\":1"),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\ncontext_length = 100000\n[[grants]]\ntool = \"Read\"\nscope = \"evidence:./**\"\n[[grants]]\ntool = \"Retrieve\"\nscope = \"evidence:**\"\n", provider.base_url()));
    std::fs::write(fixture.project().join("working-set.txt"), format!("{}\n{}\n{}\n", "unfetched opening ".repeat(50), "selected line ".repeat(50), "unfetched ending ".repeat(50))).unwrap();
    let run = fixture.cli(&["run", "--no-setup", "read it and retrieve line two twice"]);
    assert!(run.ok, "{}", run.all());
    let events = fixture.events();
    let retrievals: Vec<_> = events.iter().filter(|e| e["type"] == "stub_retrieved").collect();
    assert_eq!(retrievals.len(), 2, "{events:?}");
    for event in retrievals {
        assert_eq!(event["payload"]["retrieval"]["mode"], "span");
        assert_eq!(event["payload"]["retrieval"]["from_line"], 2);
        assert_eq!(event["payload"]["retrieval"]["lines"], 1);
    }
    let requests = provider.requests();
    let messages = requests.last().unwrap()["messages"].as_array().unwrap();
    let first = messages.iter().find(|m| m["role"] == "tool").unwrap()["content"].as_str().unwrap();
    assert!(first.contains("selected line"), "{first}");
    assert!(!first.contains("unfetched opening"), "{first}");
    assert!(!first.contains("unfetched ending"), "{first}");
}

#[test]
fn a_zero_share_releases_the_pin_and_tells_both_the_model_and_owner() {
    if let Some(reason) = enforcement::scratch_short_of(1024 * 1024) {
        enforcement::stood_down(
            "pin share release fixtures",
            Some(&reason),
            "cargo test --test retrieved_spans_share_the_pin_window_gate after the operator frees scratch space",
        );
        return;
    }
    let fixture = Fixture::new("pin-size-release");
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", "{\"path\":\"working-set.txt\"}"),
        common::retrieve_after_the_first_task_with(&fixture, READ_AFTER_THE_FIRST_TASK, ""),
        common::retrieve_after_the_first_task_with(&fixture, READ_AFTER_THE_FIRST_TASK, ""),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\ncontext_length = 100000\n[context_management]\npin_share = 0\n", provider.base_url()));
    std::fs::write(fixture.project().join("working-set.txt"), "the retrieved evidence").unwrap();
    let run = fixture.cli(&["run", "--no-setup", "read it and retrieve it twice"]);
    let seq = common::first_task_seq_under(&fixture.home()) + READ_AFTER_THE_FIRST_TASK;
    assert!(run.ok, "{}", run.all());
    let events = fixture.events();
    let releases: Vec<_> = events.iter().filter(|e| e["type"] == "unpin").collect();
    assert_eq!(releases.len(), 1, "{events:?}");
    assert_eq!(releases[0]["payload"]["unpinned_seq"], seq);
    assert_eq!(releases[0]["payload"]["unpinned_by"], "context");
    let said = run.all();
    assert_eq!(said.matches("The shared pin size budget released retrieved evidence").count(), 1, "{said}");
    assert!(said.contains("context_management.pin_share"), "{said}");
    let requests = provider.requests();
    let last = requests.last().unwrap().to_string();
    assert!(last.contains(&format!("Seq {seq} is back to its fetchable placeholder")), "{last}");
    assert!(last.contains("Retrieve brings it back"), "{last}");
}

#[test]
fn the_operator_unpin_notice_says_the_next_request_gets_a_placeholder() {
    if let Some(reason) = enforcement::scratch_short_of(2 * 1024 * 1024) {
        enforcement::stood_down(
            "operator unpin twin fixtures",
            Some(&reason),
            "cargo test --test retrieved_spans_share_the_pin_window_gate after the operator frees scratch space",
        );
        return;
    }
    let config = |base_url: String| format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{base_url}'\napi_key='fixture-key'\ncontext_length=100000\n[[grants]]\ntool='Read'\nscope='evidence:./**'\n[[grants]]\ntool='Retrieve'\nscope='evidence:**'\n");
    let twin = Fixture::new("operator-unpin-notice-twin");
    let answering = FakeProvider::start(vec![Reply::text("Ready.")]);
    twin.write_config(&config(answering.base_url()));
    std::fs::write(twin.project().join("working-set.txt"), "the original pinned evidence").unwrap();
    twin.cli_stdin(&["run", "--no-setup", "say ready"], "/exit\n");
    let seq = common::first_task_seq_in(&twin.events()) + READ_AFTER_THE_FIRST_TASK;
    let fixture = Fixture::new("operator-unpin-notice");
    let provider = FakeProvider::start(vec![Reply::tool("Read", "{\"path\":\"working-set.txt\"}"), common::retrieve_after_the_first_task_with(&fixture, READ_AFTER_THE_FIRST_TASK, ""), common::retrieve_after_the_first_task_with(&fixture, READ_AFTER_THE_FIRST_TASK, ""), Reply::text("Ready."), Reply::text("Continued.")]);
    fixture.write_config(&config(provider.base_url()));
    std::fs::write(fixture.project().join("working-set.txt"), "the original pinned evidence").unwrap();
    let run = fixture.cli_stdin(&["run", "--no-setup", "read and retrieve it twice"], &format!("/context unpin {seq}\ncontinue\n/exit\n"));
    assert_eq!(common::first_task_seq_in(&fixture.events()) + READ_AFTER_THE_FIRST_TASK, seq, "the session recorded a different number of start-up notices than its twin with the same config, so the unpin the operator typed aimed at another record");
    assert!(run.ok, "{}", run.all());
    assert!(fixture.events().iter().any(|e| e["type"]=="unpin" && e["payload"]["unpinned_by"]=="operator"), "the unpin command was never reached: {}", run.all());
    assert!(run.all().contains("fetchable placeholder") && run.all().contains("next request"), "the owner was not told what the unpin does: {}", run.all());
    assert!(!run.all().contains("It is prunable again"));
    let requests = provider.requests();
    let first_result = requests.last().unwrap()["messages"].as_array().unwrap().iter().find(|m| m["role"]=="tool").unwrap()["content"].as_str().unwrap();
    assert!(!first_result.contains("the original pinned evidence"), "{first_result}");
}

fn install_pin_window_model(fixture: &Fixture, id: &str, provider: &str, window: u32, chain: &[&str]) {
    let dir = fixture.home().join("models").join(id.replace('/', "-"));
    std::fs::create_dir_all(&dir).unwrap();
    let chain = serde_json::to_string(chain).unwrap();
    std::fs::write(dir.join("manifest.toml"), format!("[model]\nid='{id}'\nname='{id}'\nbackend='openai_compat'\nlicense_class='own'\n[connection]\nconfig_key='{provider}'\n[context]\nwindow={window}\n[capabilities]\ninstruction_tier='high'\n[fallback]\nchain={chain}\n")).unwrap();
}

#[test]
fn a_fallback_applies_the_pin_share_of_its_own_window_before_sending() {
    if let Some(reason) = enforcement::scratch_short_of(1024 * 1024) {
        enforcement::stood_down(
            "fallback pin window fixtures",
            Some(&reason),
            "cargo test --test retrieved_spans_share_the_pin_window_gate after the operator frees scratch space",
        );
        return;
    }
    let fixture = Fixture::new("pin-fallback-window");
    let primary = FakeProvider::start(vec![Reply::tool("Read", "{\"path\":\"working-set.txt\"}"), common::retrieve_after_the_first_task_with(&fixture, READ_AFTER_THE_FIRST_TASK, ""), common::retrieve_after_the_first_task_with(&fixture, READ_AFTER_THE_FIRST_TASK, ""), Reply::failure(404, "no such model")]);
    let backup = FakeProvider::start(vec![Reply::text("The backup answered.")]);
    install_pin_window_model(&fixture, "primary/model", "primary", 100_000, &["backup/model"]);
    install_pin_window_model(&fixture, "backup/model", "backup", 32768, &[]);
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='primary/model'\nbase_url='{0}'\napi_key='fixture-key'\n[providers.primary]\nbase_url='{0}'\napi_key='fixture-key'\n[providers.backup]\nbase_url='{1}'\napi_key='fixture-key'\n[context_management]\npin_share=2\n[[grants]]\ntool='Read'\nscope='evidence:./**'\n[[grants]]\ntool='Retrieve'\nscope='evidence:**'\n", primary.base_url(), backup.base_url()));
    std::fs::write(fixture.project().join("working-set.txt"), "selected evidence ".repeat(120)).unwrap();
    let run = fixture.cli(&["run", "--no-setup", "read and retrieve it twice"]);
    let seq = common::first_task_seq_under(&fixture.home()) + READ_AFTER_THE_FIRST_TASK;
    assert!(run.ok && run.all().contains("The backup answered."), "{}", run.all());
    assert_eq!(backup.requests().len(), 1, "the backup was not reached exactly once");
    let primary_requests = primary.requests();
    let primary_result = primary_requests.last().unwrap()["messages"].as_array().unwrap().iter().find(|m|m["role"]=="tool").unwrap()["content"].as_str().unwrap();
    assert!(primary_result.contains("selected evidence"), "the fixture released its pin before falling back: {primary_result}");
    let events = fixture.events();
    let release = events.iter().find(|e| e["type"]=="unpin" && e["payload"]["unpinned_seq"]==seq).expect("the fallback used the primary's pin window");
    assert!(release["payload"]["reason"].as_str().unwrap().contains("pin_share"));
    let requests = backup.requests();
    let first_result = requests[0]["messages"].as_array().unwrap().iter().find(|m| m["role"]=="tool").unwrap()["content"].as_str().unwrap();
    assert!(!first_result.contains("selected evidence"), "the over-budget pin reached the backup: {first_result}");
}

#[test]
fn a_fallback_refreshes_the_pin_window_after_its_first_response() {
    if let Some(reason) = enforcement::scratch_short_of(1024 * 1024) {
        enforcement::stood_down(
            "refreshed pin window fixtures",
            Some(&reason),
            "cargo test --test retrieved_spans_share_the_pin_window_gate after the operator frees scratch space",
        );
        return;
    }
    let fixture = Fixture::new("pin-refreshed-window");
    let primary = FakeProvider::start(vec![Reply::tool("Read", "{\"path\":\"working-set.txt\"}"), common::retrieve_after_the_first_task_with(&fixture, READ_AFTER_THE_FIRST_TASK, ""), common::retrieve_after_the_first_task_with(&fixture, READ_AFTER_THE_FIRST_TASK, ""), Reply::failure(404, "no such model")]);
    let backup = FakeProvider::start(vec![Reply::tool("Read", "{\"path\":\"other.txt\"}"), Reply::text("Backup finished.")]);
    backup.metadata("/api/ps", serde_json::json!({"models":[{"name":"backup/model","context_length":65536}]}), Some(serde_json::json!({"models":[{"name":"backup/model","context_length":32768}]})));
    install_pin_window_model(&fixture, "primary/model", "primary", 100_000, &["backup/model"]);
    install_pin_window_model(&fixture, "backup/model", "backup", 65536, &[]);
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='primary/model'\nbase_url='{0}'\napi_key='fixture-key'\n[providers.primary]\nbase_url='{0}'\napi_key='fixture-key'\n[providers.backup]\nbase_url='{1}'\napi_key='fixture-key'\n[context_management]\npin_share=2\n[[grants]]\ntool='Read'\nscope='evidence:./**'\n[[grants]]\ntool='Retrieve'\nscope='evidence:**'\n", primary.base_url(), backup.base_url()));
    std::fs::write(fixture.project().join("working-set.txt"), "selected evidence ".repeat(120)).unwrap();
    std::fs::write(fixture.project().join("other.txt"), "a short result").unwrap();
    let run = fixture.cli(&["run", "--no-setup", "read and retrieve it twice"]);
    let seq = common::first_task_seq_under(&fixture.home()) + READ_AFTER_THE_FIRST_TASK;
    assert!(run.ok && run.all().contains("Backup finished."), "{}", run.all());
    let requests = backup.requests();
    assert_eq!(requests.len(), 2);
    let first_result = |index: usize| requests[index]["messages"].as_array().unwrap().iter().find(|m| m["role"]=="tool").unwrap()["content"].as_str().unwrap();
    assert!(first_result(0).contains("selected evidence"), "the initial backup window released the pin early");
    assert!(fixture.events().iter().any(|e| e["type"]=="unpin" && e["payload"]["unpinned_seq"]==seq && e["payload"]["reason"].as_str().is_some_and(|reason| reason.contains("pin_share"))), "the refreshed backup window did not release the pin");
    assert!(!first_result(1).contains("selected evidence"), "the refreshed backup received an over-budget pin");
}

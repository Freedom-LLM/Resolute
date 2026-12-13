mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn a_call_for(tool: &str) -> Option<serde_json::Value> {
    Some(match tool {
        "Bash" => serde_json::json!({"command": "echo reached"}),
        "Offer" => serde_json::json!({"path": "a.txt"}),
        "Read" => serde_json::json!({"path": "a.txt"}),
        "Write" => serde_json::json!({"path": "b.txt", "content": "written"}),
        "Edit" => serde_json::json!({"path": "a.txt", "old_string": "hello", "new_string": "hullo"}),
        "Grep" => serde_json::json!({"pattern": "hullo"}),
        "Glob" => serde_json::json!({"pattern": "*.txt"}),
        "WebFetch" => serde_json::json!({"url": "http://127.0.0.1:9/"}),
        "AskUser" => serde_json::json!({"question": "Go on?"}),
        "memory" => serde_json::json!({"action": "list"}),
        "Spawn" => serde_json::json!({"goal": "say done", "wait": true}),
        "SendMessage" => serde_json::json!({"recipient": "nobody", "message_type": "status", "content": "x"}),
        "Retrieve" => serde_json::json!({"seq": 1}),
        "Patch" => serde_json::json!({"path": "a.txt", "patch": "not a diff"}),
        "Tree" => serde_json::json!({}),
        "Diff" => serde_json::json!({"source": "a.txt", "target": "b.txt"}),
        "Git" => serde_json::json!({"command": "status"}),
        "Process" => serde_json::json!({"action": "list"}),
        "Notebook" => serde_json::json!({"path": "missing.ipynb", "action": "read"}),
        "Todo" => serde_json::json!({"action": "read"}),
        "Snapshot" => serde_json::json!({"action": "list"}),
        "Convert" => serde_json::json!({"source": "a.txt", "target_format": "json"}),
        "Scan" => serde_json::json!({"path": "a.txt"}),
        "Orchestrate" => serde_json::json!({"action": "inspect", "container_id": "none"}),
        "Canary" => serde_json::json!({"action": "list"}),
        "Report" => serde_json::json!({"metric": "measured", "value": 1}),
        "Project" => serde_json::json!({"action": "board"}),
        "Schedule" => serde_json::json!({"action": "next", "count": 3}),
        "FindTools" => serde_json::json!({"query": "issue"}),
        _ => return None,
    })
}

#[test]
fn every_native_tool_the_model_is_offered_answers_from_its_executor() {
    let offered: Vec<&str> = resolute::tools::NATIVE
        .iter()
        .map(|tool| tool.name)
        .filter(|name| resolute::tools::exec::is_implemented(name))
        .collect();
    assert!(offered.len() >= 20, "only {} native tools are implemented", offered.len());
    let calls: Vec<(&str, String)> = offered
        .iter()
        .filter_map(|name| a_call_for(name).map(|args| (*name, args.to_string())))
        .collect();
    let unasked: Vec<&&str> = offered
        .iter()
        .filter(|name| !calls.iter().any(|(called, _)| called == *name) && **name != "WebSearch")
        .collect();
    assert!(unasked.is_empty(), "native tools this harness does not call: {unasked:?}");

    let provider = FakeProvider::start(vec![
        Reply::tools(&calls),
        Reply::text("Child done."),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("every-native-tool");
    std::fs::write(fixture.project().join("a.txt"), "hello\n").unwrap();
    let grants: String = calls
        .iter()
        .flat_map(|(tool, _)| {
            ["evidence:./**", "write:./**", "execute:./**", "neutral:**"]
                .into_iter()
                .map(move |scope| format!("[[grants]]\ntool = \"{tool}\"\nscope = \"{scope}\"\n\n"))
        })
        .collect();
    fixture.write_config(&format!(
        "unlimited_per_turn = true\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\n\
         base_url = \"{}\"\napi_key = \"test-key\"\n\n{grants}",
        provider.base_url()
    ));
    let run = fixture.cli_stdin(&["run", "use every tool"], "yes\ny\n");

    let events = fixture.events();
    let requested = events_of(&events, "tool_call");
    let answered = events_of(&events, "tool_result");
    let mut unanswered = Vec::new();
    let mut not_reached = Vec::new();
    for (tool, _) in &calls {
        let Some(call) = requested.iter().find(|e| e["payload"]["tool"] == *tool) else {
            unanswered.push(format!("{tool}: never called"));
            continue;
        };
        let call_id = &call["payload"]["call_id"];
        let Some(result) = answered.iter().find(|e| &e["payload"]["call_id"] == call_id) else {
            unanswered.push(format!("{tool}: no result"));
            continue;
        };
        let payload = &result["payload"];
        let from_the_executor = payload["success"] == true
            || payload["error"]
                .as_str()
                .is_some_and(|error| {
                    let error = if *tool == "Orchestrate" {
                        ["podman", "docker"].iter().find_map(|runtime| error.strip_prefix(&format!("Orchestrate is using {runtime}. "))).unwrap_or(error)
                    } else {
                        error
                    };
                    error.starts_with(&format!("{tool}: "))
                });
        if !from_the_executor {
            not_reached.push(format!("{tool}: {payload}"));
        }
    }
    assert!(
        unanswered.is_empty() && not_reached.is_empty(),
        "native tools that did not answer from their executor:\n  {}\n  {}\n{}",
        unanswered.join("\n  "),
        not_reached.join("\n  "),
        run.all()
    );
}

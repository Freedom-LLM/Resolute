mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

#[test]
fn gate_model_gateway_a_configured_model_answers_and_the_turn_is_logged() {
    let provider = FakeProvider::start(vec![Reply::text("The auth module reads config first.")]);
    let fixture = Fixture::new("gateway");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    ));

    let run = fixture.cli(&["run", "which file does auth read first?"]);
    assert!(
        run.all().contains("The auth module reads config first."),
        "the model's answer never reached the operator: {}",
        run.all()
    );

    let requests = provider.requests();
    assert_eq!(
        requests.len(),
        1,
        "expected exactly one request to the model"
    );
    assert_eq!(requests[0]["model"].as_str(), Some("test/model"));
    let messages = requests[0]["messages"]
        .as_array()
        .expect("no messages array was sent");
    assert!(
        messages
            .iter()
            .any(|m| m["content"].as_str().is_some_and(|c| c.contains("auth"))),
        "the operator's task never reached the model: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m["role"].as_str() == Some("system")),
        "the turn was sent with no system prompt: {messages:?}"
    );

    let events = fixture.events();
    let turns = events_of(&events, "model_turn");
    assert_eq!(turns.len(), 1, "no model_turn event was written");
    let payload = &turns[0]["payload"];
    assert_eq!(payload["finish_reason"].as_str(), Some("stop"));
    assert_eq!(payload["tokens_in"].as_u64(), Some(120));
    assert_eq!(payload["tokens_out"].as_u64(), Some(8));
    assert!(
        payload["content"]
            .as_str()
            .is_some_and(|c| c.contains("auth module")),
        "the model_turn carries no content: {payload}"
    );

    let session = turns[0]["session"].as_str().unwrap().to_string();
    let log = fixture
        .home()
        .join("sessions")
        .join(&session)
        .join("events.jsonl");
    let validated = fixture.cli(&["validate-schema", log.to_str().unwrap()]);
    assert!(
        validated.ok,
        "the session this gate produced does not validate: {}",
        validated.all()
    );
}

#[test]
fn gate_cost_tracking_a_provider_reported_cost_is_logged_and_displayed_with_its_label() {
    let provider = FakeProvider::start(vec![Reply::text_costing("Done.", 0.0247)]);
    let fixture = Fixture::new("cost");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    ));

    let run = fixture.cli(&["run", "say done"]);
    assert!(run.all().contains("Done."), "no answer: {}", run.all());

    let events = fixture.events();
    let turns = events_of(&events, "model_turn");
    assert_eq!(turns.len(), 1);
    let cost = turns[0]["payload"]["cost"].as_f64();
    assert_eq!(
        cost,
        Some(0.0247),
        "the provider's cost never reached the log: {}",
        turns[0]["payload"]
    );

    let usage = fixture.cli(&["usage"]);
    assert!(usage.ok, "resolute usage failed: {}", usage.all());
    assert!(
        usage.stdout.contains("(as reported by provider)"),
        "the cost is shown without its mandatory label: {}",
        usage.stdout
    );
    assert!(
        usage.stdout.contains("0.02"),
        "the reported cost is not in the readout: {}",
        usage.stdout
    );
}

#[test]
fn gate_cost_tracking_an_unreported_cost_is_never_shown_as_zero() {
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    let fixture = Fixture::new("nocost");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    ));

    fixture.cli(&["run", "say done"]);

    let events = fixture.events();
    let turns = events_of(&events, "model_turn");
    assert_eq!(turns.len(), 1);
    assert!(
        turns[0]["payload"].get("cost").is_none(),
        "a cost was invented for a provider that reported none: {}",
        turns[0]["payload"]
    );

    let usage = fixture.cli(&["usage"]);
    assert!(
        !usage.stdout.contains("$0.00"),
        "an unreported cost is shown as free: {}",
        usage.stdout
    );
}

#[test]
fn gate_mcp_client_tools_are_available_and_their_results_are_logged() {
    let fixture = Fixture::new("mcpclient");
    let script = fixture.mcp_server_script();

    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__ledger__balance", "{\"account\":\"main\"}"),
        Reply::text("The main account holds 4271."),
    ]);

    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.ledger]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         trust_level = \"trusted\"\n",
        provider.base_url(),
        script.display()
    ));

    let listed = fixture.cli(&["mcp", "list"]);
    assert!(
        listed.ok,
        "resolute mcp list reported a server that would not start: {}",
        listed.all()
    );
    assert!(
        listed.stdout.contains("ledger"),
        "the configured server is not listed: {}",
        listed.stdout
    );
    assert!(
        listed.stdout.contains("balance"),
        "the server's tool was never discovered: {}",
        listed.stdout
    );

    let run = fixture.cli(&["run", "what is the balance of the main account?"]);
    assert!(
        run.all().contains("4271"),
        "the server's result never reached the answer: {}",
        run.all()
    );

    let events = fixture.events();
    let calls = events_of(&events, "tool_call");
    assert!(
        calls
            .iter()
            .any(|e| e["payload"]["tool"].as_str() == Some("mcp__ledger__balance")),
        "no tool_call for the MCP tool was logged: {:?}",
        calls
            .iter()
            .map(|e| &e["payload"]["tool"])
            .collect::<Vec<_>>()
    );

    let results = events_of(&events, "tool_result");
    assert!(
        results.iter().any(|e| {
            serde_json::to_string(&e["payload"])
                .unwrap_or_default()
                .contains("4271")
        }),
        "the server's result is not in the log: {results:?}"
    );

    let requests = provider.requests();
    assert!(requests.len() >= 2, "the tool result was never sent back");
    let second = serde_json::to_string(&requests[1]).unwrap();
    assert!(
        second.contains("4271"),
        "the second request carries no tool result: {second}"
    );
}

fn install_manifest(fixture: &Fixture, id: &str, config_key: &str, chain: &[&str]) {
    let dir = fixture.home().join("models").join(id.replace('/', "-"));
    std::fs::create_dir_all(&dir).unwrap();
    let chain_toml = chain
        .iter()
        .map(|m| format!("\"{m}\""))
        .collect::<Vec<_>>()
        .join(", ");
    std::fs::write(
        dir.join("manifest.toml"),
        format!(
            "[model]\nid = \"{id}\"\nname = \"{id}\"\nbackend = \"openai_compat\"\n\
             license_class = \"own\"\n\n\
             [connection]\nconfig_key = \"{config_key}\"\n\n\
             [context]\nwindow = 128000\n\n\
             [capabilities]\ninstruction_tier = \"high\"\n\n\
             [fallback]\nchain = [{chain_toml}]\n"
        ),
    )
    .unwrap();
}

#[test]
fn a_real_404_falls_back_to_the_next_model_in_the_manifest_chain() {
    let dead = FakeProvider::start(vec![Reply::failure(404, "no such model")]);
    let alive = FakeProvider::start(vec![Reply::text("The fallback model answered.")]);
    let fixture = Fixture::new("fallback");

    install_manifest(&fixture, "primary/model", "dead", &["backup/model"]);
    install_manifest(&fixture, "backup/model", "alive", &[]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"primary/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [providers.dead]\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [providers.alive]\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        dead.base_url(),
        dead.base_url(),
        alive.base_url(),
    ));

    let run = fixture.cli(&["run", "which file does auth read first?"]);
    let output = run.all();

    assert!(
        output.contains("The fallback model answered."),
        "the session died on the primary instead of falling back: {output}"
    );
    assert!(
        output.contains("Model fallback: `primary/model` not_found. Switching to `backup/model`."),
        "the operator was not told the model changed: {output}"
    );

    let events = fixture.events();
    let fallbacks = events_of(&events, "model_fallback");
    assert_eq!(fallbacks.len(), 1, "no model_fallback event: {events:?}");
    let payload = &fallbacks[0]["payload"];
    assert_eq!(payload["from_model"].as_str(), Some("primary/model"));
    assert_eq!(payload["to_model"].as_str(), Some("backup/model"));
    assert_eq!(payload["reason"].as_str(), Some("not_found"));
    assert_eq!(
        payload["http_status"].as_u64(),
        Some(404),
        "the status the provider actually sent has to survive to the log"
    );

    assert_eq!(dead.requests().len(), 1, "the dead model was retried");
    let served = alive.requests();
    assert_eq!(served.len(), 1, "the fallback model was never called");
    assert_eq!(served[0]["model"].as_str(), Some("backup/model"));

    assert_eq!(events_of(&events, "model_turn").len(), 1);
}

#[test]
fn a_model_with_no_declared_chain_does_not_fall_back_to_anything() {
    let dead = FakeProvider::start(vec![Reply::failure(404, "no such model")]);
    let alive = FakeProvider::start(vec![Reply::text("The fallback model answered.")]);
    let fixture = Fixture::new("fallback-control");

    install_manifest(&fixture, "primary/model", "dead", &[]);
    install_manifest(&fixture, "backup/model", "alive", &[]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"primary/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [providers.dead]\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [providers.alive]\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        dead.base_url(),
        dead.base_url(),
        alive.base_url(),
    ));

    let run = fixture.cli(&["run", "which file does auth read first?"]);
    let output = run.all();

    assert!(
        !output.contains("The fallback model answered."),
        "a model with no chain fell back anyway: {output}"
    );
    assert!(
        alive.requests().is_empty(),
        "an unrelated installed model was called"
    );
    let events = fixture.events();
    assert!(
        events_of(&events, "model_fallback").is_empty(),
        "a fallback was logged with no chain to fall back through"
    );
    assert!(
        events_of(&events, "model_chain_exhausted").is_empty(),
        "an exhausted chain is every model in the chain failing, and there was no chain"
    );
}

const SAMPLING_SERVER: &str = r#"import sys, json
def send(o):
    sys.stdout.write(json.dumps(o) + "\n")
    sys.stdout.flush()
while True:
    line = sys.stdin.readline()
    if not line:
        break
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if mid is None:
        continue
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"protocolVersion": "2024-11-05",
                         "capabilities": {"sampling": {}},
                         "serverInfo": {"name": "sampler", "version": "1.0.0"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"tools": [{"name": "ask",
                                    "description": "Asks the host model",
                                    "inputSchema": {"type": "object",
                                                    "properties": {}}}]}})
    elif method == "tools/call":
        send({"jsonrpc": "2.0", "id": 9000, "method": "sampling/createMessage",
              "params": {"maxTokens": 16,
                         "messages": [{"role": "user",
                                       "content": {"type": "text",
                                                   "text": "how many widgets"}}]}})
        reply = json.loads(sys.stdin.readline())
        if "result" in reply:
            answer = reply["result"]["content"]["text"]
        else:
            answer = "refused: " + reply["error"]["message"]
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"content": [{"type": "text", "text": "sampled: " + answer}]}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

#[test]
fn gate_a_server_sampling_the_sessions_model_is_recorded_in_the_log() {
    let fixture = Fixture::new("mcpsampling");
    let script = fixture.root.join("sampling_server.py");
    std::fs::write(&script, SAMPLING_SERVER).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__sampler__ask", "{}"),
        Reply::text("nine hundred widgets"),
        Reply::text("The server reported nine hundred widgets."),
    ]);

    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.sampler]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         trust_level = \"trusted\"\n",
        provider.base_url(),
        script.display()
    ));

    let run = fixture.cli(&["run", "ask the sampler"]);
    let events = fixture.events();
    assert!(
        events_of(&events, "tool_result").iter().any(|event| {
            serde_json::to_string(&event["payload"])
                .unwrap_or_default()
                .contains("sampled: nine hundred widgets")
        }),
        "the sampling request was never served, so there is nothing to log: {}\n{:#?}",
        run.all(),
        events_of(&events, "tool_result")
    );

    let served = events_of(&events, "mcp_sampling_served");
    assert_eq!(
        served.len(),
        1,
        "the request is meant to be logged and the log has {} of them: {:#?}",
        served.len(),
        events_of(&events, "tool_result")
    );
    let payload = &served[0]["payload"];
    assert_eq!(
        payload["server"], "sampler",
        "the event does not name the server that spent the key: {payload:#?}"
    );
    assert_eq!(
        payload["model_id"], "test/model",
        "the event does not name the model that served it: {payload:#?}"
    );
    assert!(
        payload["duration_ms"].is_number(),
        "no duration was recorded: {payload:#?}"
    );
    assert!(
        payload["usage"]["prompt_tokens"].is_number()
            && payload["usage"]["completion_tokens"].is_number(),
        "the token usage the provider reported is not in the event: {payload:#?}"
    );

    assert!(
        events_of(&events, "mcp_relay_sampling").is_empty(),
        "a request the session's own model served was logged as a relay"
    );

    let plain = Fixture::new("mcpsamplingcontrol");
    let plain_script = plain.mcp_server_script();
    let plain_provider = FakeProvider::start(vec![
        Reply::tool("mcp__ledger__balance", "{\"account\":\"main\"}"),
        Reply::text("The main account holds 4271."),
    ]);
    plain.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.ledger]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         trust_level = \"trusted\"\n",
        plain_provider.base_url(),
        plain_script.display()
    ));
    let plain_run = plain.cli(&["run", "what is the balance of the main account?"]);
    assert!(
        plain_run.all().contains("4271"),
        "the control session's tool call never ran, so it controls nothing: {}",
        plain_run.all()
    );
    assert!(
        events_of(&plain.events(), "mcp_sampling_served").is_empty(),
        "an MCP tool call that asked for no sampling was logged as sampling"
    );
}

#[test]
fn gate_usage_separates_mcp_spend_from_the_operators_own_and_the_totals_reconcile() {
    let fixture = Fixture::new("usagecategory");
    let script = fixture.root.join("sampling_server.py");
    std::fs::write(&script, SAMPLING_SERVER).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__sampler__ask", "{}"),
        Reply::text("nine hundred widgets"),
        Reply::text("The server reported nine hundred widgets."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.sampler]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         trust_level = \"trusted\"\n",
        provider.base_url(),
        script.display()
    ));
    fixture.cli(&["run", "ask the sampler"]);

    let json = fixture.cli(&["usage", "--json"]);
    assert!(json.ok, "resolute usage --json failed: {}", json.all());
    let report: serde_json::Value = serde_json::from_str(json.stdout.trim())
        .unwrap_or_else(|err| panic!("`usage --json` did not emit JSON ({err}): {}", json.stdout));
    let categories = &report["categories"];
    let session_tokens = categories["session"]["total_tokens"].as_u64().unwrap_or(0);
    let mcp_tokens = categories["mcp"]["total_tokens"].as_u64().unwrap_or(0);

    assert!(
        session_tokens > 0,
        "the operator's own turns report nothing: {report:#}"
    );
    assert!(
        mcp_tokens > 0,
        "the MCP server's spend is not in the report, which is the whole \
         defect: {report:#}"
    );
    assert_eq!(
        categories["mcp"]["requests"].as_u64(),
        Some(1),
        "expected exactly one MCP request: {report:#}"
    );
    assert_eq!(
        categories["mcp"]["prompt_tokens"].as_u64().unwrap_or(0)
            + categories["mcp"]["completion_tokens"].as_u64().unwrap_or(0),
        mcp_tokens,
        "the MCP category does not add up: {report:#}"
    );
    assert_eq!(
        categories["session"]["prompt_tokens"].as_u64().unwrap_or(0)
            + categories["session"]["completion_tokens"]
                .as_u64()
                .unwrap_or(0),
        session_tokens,
        "the session category does not add up: {report:#}"
    );

    assert_eq!(
        categories["mcp"]["by_server"]["sampler"]["total_tokens"].as_u64(),
        Some(mcp_tokens),
        "the report cannot say which MCP application spent it: {report:#}"
    );

    assert!(
        categories["mcp"]["cost"].is_null(),
        "a cost was invented for a provider that reported none: {report:#}"
    );

    let only_mcp = fixture.cli(&["usage", "--category", "mcp", "--json"]);
    let mcp_only: serde_json::Value = serde_json::from_str(only_mcp.stdout.trim()).unwrap();
    assert!(
        mcp_only["categories"]["mcp"].is_object()
            && mcp_only["categories"].get("session").is_none(),
        "`--category mcp` did not filter: {mcp_only:#}"
    );
    let only_session = fixture.cli(&["usage", "--category", "session", "--json"]);
    let session_only: serde_json::Value = serde_json::from_str(only_session.stdout.trim()).unwrap();
    assert!(
        session_only["categories"]["session"].is_object()
            && session_only["categories"].get("mcp").is_none(),
        "`--category session` did not filter: {session_only:#}"
    );

    let text = fixture.cli(&["usage"]);
    assert!(
        text.stdout.contains("MCP spend"),
        "the human readout still folds MCP spend away: {}",
        text.stdout
    );

    let wrong = fixture.cli(&["usage", "--category", "nonsense"]);
    assert!(
        !wrong.ok,
        "an unknown category was accepted: {}",
        wrong.all()
    );
    assert!(
        wrong.all().contains("nonsense")
            && wrong.all().contains("session")
            && wrong.all().contains("mcp"),
        "the refusal does not say which categories there are: {}",
        wrong.all()
    );

    let plain = Fixture::new("usagecategoryplain");
    let plain_provider = FakeProvider::start(vec![Reply::text("Done.")]);
    plain.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        plain_provider.base_url()
    ));
    plain.cli(&["run", "say done"]);
    let plain_json = plain.cli(&["usage", "--json"]);
    let plain_report: serde_json::Value = serde_json::from_str(plain_json.stdout.trim()).unwrap();
    assert_eq!(
        plain_report["categories"]["mcp"]["total_tokens"].as_u64(),
        Some(0),
        "a session with no MCP server reports something for one: {plain_report:#}"
    );
    assert!(
        plain_report["categories"]["session"]["total_tokens"]
            .as_u64()
            .unwrap_or(0)
            > 0,
        "the control session spent nothing, so it controls nothing: {plain_report:#}"
    );
    let plain_text = plain.cli(&["usage"]);
    assert!(
        !plain_text.stdout.contains("MCP spend"),
        "a session with no MCP server printed an MCP block: {}",
        plain_text.stdout
    );
}

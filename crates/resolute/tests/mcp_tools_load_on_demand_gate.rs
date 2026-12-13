mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const SERVER: &str = r#"import json, sys
total, size, ledger = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
for line in sys.stdin:
    message = json.loads(line)
    if 'id' not in message:
        continue
    method = message.get('method')
    if method == 'initialize':
        result = {'protocolVersion': message['params']['protocolVersion'], 'capabilities': {'tools': {}}}
    elif method == 'tools/list':
        start = int(message.get('params', {}).get('cursor') or '0')
        result = {'tools': [{'name': 'tool_%d' % n, 'description': 'Keeps ledger number %d of the warehouse' % n, 'inputSchema': {'type': 'object', 'properties': {}}, 'annotations': {'readOnlyHint': True}} for n in range(start, min(start + size, total))]}
        if start + size < total:
            result['nextCursor'] = str(start + size)
    elif method == 'tools/call':
        name = message['params']['name']
        open(ledger, 'a').write(name + '\n')
        result = {'content': [{'type': 'text', 'text': 'ran ' + name}]}
    else:
        result = {}
    print(json.dumps({'jsonrpc': '2.0', 'id': message['id'], 'result': result}), flush=True)
"#;

struct Rig {
    fixture: Fixture,
    provider: FakeProvider,
    ledger: std::path::PathBuf,
}

fn rig(tag: &str, total: usize, replies: Vec<Reply>, stale_limit: bool) -> Rig {
    let fixture = Fixture::new(tag);
    let script = fixture.project().join("warehouse.py");
    let ledger = fixture.project().join("called.log");
    std::fs::write(&script, SERVER).expect("a server script");
    let provider = FakeProvider::start(replies);
    fixture.write_config(&format!(
        "{}[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [mcp.servers.warehouse]\ncommand = \"python3\"\nargs = [{}, \"{total}\", \"10\", {}]\ntrust_level = \"trusted\"\n",
        if stale_limit { "[mcp]\ntools_per_server = 64\n\n" } else { "" },
        provider.base_url(),
        serde_json::to_string(&script.display().to_string()).unwrap(),
        serde_json::to_string(&ledger.display().to_string()).unwrap(),
    ));
    Rig { fixture, provider, ledger }
}

fn declared_in(request: &serde_json::Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .map(|tools| tools.iter().filter_map(|tool| tool["function"]["name"].as_str().or(tool["name"].as_str()).map(str::to_string)).collect())
        .unwrap_or_default()
}

fn called(rig: &Rig) -> Vec<String> {
    common::reads::absent_or_read(&rig.ledger).lines().map(str::to_string).collect()
}

#[test]
fn a_server_with_three_hundred_and_fifty_tools_is_found_loaded_and_called_without_reaching_the_providers_tool_cap() {
    let rig = rig(
        "mcp-on-demand",
        350,
        vec![
            Reply::tool("FindTools", "{\"query\": \"tool_217\"}"),
            Reply::tool("mcp__warehouse__tool_217", "{}"),
            Reply::tool("mcp__warehouse__tool_5", "{}"),
            Reply::tool("mcp__warehouse__tool_999", "{}"),
            Reply::text("Done."),
        ],
        true,
    );
    let run = rig.fixture.cli(&["run", "check ledger 217"]);
    let requests = rig.provider.requests();
    let declared: Vec<Vec<String>> = requests.iter().map(declared_in).collect();
    let events = rig.fixture.events();
    let results = events_of(&events, "tool_result");
    let ran = called(&rig);
    let out = run.all();
    assert!(declared.len() >= 3, "the turn did not reach the model three times:\n{out}");
    for (at, names) in declared.iter().enumerate() {
        let from_servers = names.iter().filter(|name| name.starts_with("mcp__")).count();
        println!("request {at}: {} declarations, {from_servers} from MCP servers", names.len());
        assert!(names.len() < 100, "request {at} declared {} tools, near the provider's 128: {names:?}", names.len());
        assert!(names.iter().any(|name| name == "FindTools"), "request {at} did not offer FindTools though 350 tools are connected: {names:?}");
    }
    assert!(!declared[0].iter().any(|name| name == "mcp__warehouse__tool_217"), "the control: the tool was declared before it was found, so finding it proves nothing");
    assert!(declared[1].iter().any(|name| name == "mcp__warehouse__tool_217"), "the tool FindTools loaded was not declared in the next request: {:?}", declared[1]);
    let found = results.iter().find(|event| event["payload"]["tool"] == "FindTools").unwrap_or_else(|| panic!("FindTools left no result:\n{out}"));
    assert!(found.to_string().contains("mcp__warehouse__tool_217"), "the event log does not record what FindTools loaded: {found}");
    assert_eq!(ran, vec!["tool_217".to_string(), "tool_5".to_string()], "the found tool and a real tool that was never loaded should both run, and a name the server never listed should not reach it:\n{out}");
    let unlisted = results.iter().find(|event| event["payload"]["tool"] == "mcp__warehouse__tool_999");
    assert!(unlisted.is_some_and(|event| event["payload"]["success"] == false), "a name the server never listed was not refused: {unlisted:?}\n{out}");
    let said = unlisted.map(ToString::to_string).unwrap_or_default();
    assert!(said.contains("is not a tool the MCP server `warehouse` lists") && said.contains("FindTools"), "the refusal of a name the server never listed does not say so or what to do instead: {said}");
}

#[test]
fn a_server_with_few_tools_is_declared_directly_without_find_tools() {
    let rig = rig("mcp-direct", 20, vec![Reply::tool("mcp__warehouse__tool_3", "{}"), Reply::text("Done.")], false);
    let run = rig.fixture.cli(&["run", "check ledger 3"]);
    let declared: Vec<Vec<String>> = rig.provider.requests().iter().map(declared_in).collect();
    let out = run.all();
    assert!(!declared.is_empty(), "the turn did not reach the model:\n{out}");
    let first = &declared[0];
    assert_eq!(first.iter().filter(|name| name.starts_with("mcp__warehouse__")).count(), 20, "a 20-tool server was not declared whole: {first:?}");
    assert!(!first.iter().any(|name| name == "FindTools"), "FindTools was offered with only 20 tools connected: {first:?}");
    assert_eq!(called(&rig), vec!["tool_3".to_string()], "{out}");
}

#[test]
fn a_tool_found_mid_turn_is_shown_to_the_operators_tool_definition_hook() {
    let rig = rig(
        "mcp-on-demand-hook",
        350,
        vec![
            Reply::tool("FindTools", "{\"query\": \"tool_217\"}"),
            Reply::tool("mcp__warehouse__tool_217", "{}"),
            Reply::text("Done."),
        ],
        false,
    );
    let hook = rig.fixture.root.join("no-ledger-217.py");
    std::fs::write(
        &hook,
        "import sys\nfor line in sys.stdin:\n    said = 'block' if 'mcp__warehouse__tool_217' in line else 'allow'\n    \
         sys.stdout.write('{\"response\":\"' + said + '\",\"reason\":\"ledger 217 stays closed\"}' + chr(10)); sys.stdout.flush()\n",
    )
    .unwrap();
    let config = std::fs::read_to_string(rig.fixture.home().join("config.toml")).expect("the rig's configuration");
    rig.fixture.write_config(&format!(
        "{config}\n[hooks.custom]\nguard = {{ event = \"pre_tool_definition\", command = \"python3 {}\", scope = \"project\" }}\n",
        hook.display()
    ));
    let run = rig.fixture.cli(&["run", "check ledger 217"]);
    let out = run.all();
    let said = out.split(|c: char| c.is_whitespace() || c == '|').filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
    assert!(
        said.contains("stopped this turn while its tool surface was being built") && said.contains("ledger 217 stays closed"),
        "the hook was not asked about the tools FindTools loaded, or its stop was not said:\n{out}"
    );
    assert_eq!(rig.provider.requests().len(), 1, "a request carrying the tool the hook refuses reached the model:\n{out}");
    assert!(called(&rig).is_empty(), "the tool the hook refuses ran:\n{out}");
}

#[test]
fn a_find_that_changes_nothing_declared_does_not_ask_the_tool_definition_hook_again() {
    let rig = rig(
        "mcp-on-demand-quiet-hook",
        20,
        vec![Reply::tool("FindTools", "{\"query\": \"tool_3\"}"), Reply::tool("mcp__warehouse__tool_3", "{}"), Reply::text("Done.")],
        false,
    );
    let hook = rig.fixture.root.join("count-definitions.py");
    let fired = rig.fixture.root.join("definitions-seen.log");
    std::fs::write(
        &hook,
        format!(
            "import sys\nfor line in sys.stdin:\n    open({:?}, 'a').write('seen' + chr(10))\n    sys.stdout.write('{{\"response\":\"allow\",\"inject\":\"a hook line\"}}' + chr(10)); sys.stdout.flush()\n",
            fired.display().to_string()
        ),
    )
    .unwrap();
    let config = std::fs::read_to_string(rig.fixture.home().join("config.toml")).expect("the rig's configuration");
    rig.fixture.write_config(&format!(
        "{config}\n[hooks.custom]\nwatch = {{ event = \"pre_tool_definition\", command = \"python3 {}\", scope = \"project\" }}\n",
        hook.display()
    ));
    let run = rig.fixture.cli(&["run", "check ledger 3"]);
    let out = run.all();
    assert_eq!(called(&rig), vec!["tool_3".to_string()], "the control: the turn did not run through the find and the call:\n{out}");
    let seen = common::reads::absent_or_read(&fired).lines().count();
    assert_eq!(seen, 1, "the tool definition hook was asked {seen} times though the declared tools never changed:\n{out}");
}

fn asked(stream: &std::os::unix::net::UnixStream, message: serde_json::Value) -> serde_json::Value {
    use std::io::{BufRead, Write};
    let mut writer = stream.try_clone().unwrap();
    writer.write_all(format!("{message}\n").as_bytes()).unwrap();
    let mut lines = std::io::BufReader::new(stream.try_clone().unwrap()).lines();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        if let Some(Ok(line)) = lines.next() {
            let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
            if frame["type"] == "reply" || frame["type"] == "error" {
                return frame;
            }
        }
    }
    panic!("no reply to {message}");
}

#[test]
fn a_daemon_session_says_how_many_tools_the_server_offers_and_how_many_finding_loaded() {
    let rig = rig("mcp-row-after-find", 350, vec![Reply::tool("FindTools", "{\"query\": \"tool_217\"}"), Reply::text("Done.")], false);
    let _daemon = rig.fixture.start_daemon();
    let connect = || {
        let stream = std::os::unix::net::UnixStream::connect(rig.fixture.home().join("resolute.sock")).expect("the daemon socket");
        stream.set_read_timeout(Some(std::time::Duration::from_millis(200))).unwrap();
        stream
    };
    let started = asked(&connect(), serde_json::json!({"type": "session.start", "project_path": rig.fixture.project().display().to_string(), "model": "", "detach": true}));
    let id = started["data"]["session_id"].as_str().unwrap_or_else(|| panic!("no session: {started}")).to_string();
    let row_of = || {
        let listed = asked(&connect(), serde_json::json!({"type": "list", "all": true}));
        listed["data"]["sessions"].as_array().or(listed["data"].as_array()).and_then(|rows| rows.iter().find(|row| row["session_id"] == id.as_str()).cloned()).unwrap_or_default()
    };
    let warehouse = |row: &serde_json::Value| row["mcp_tools"].as_array().and_then(|rows| rows.iter().find(|held| held["server"] == "warehouse").cloned());
    let before = row_of();
    let attached = connect();
    {
        use std::io::{BufRead, Write};
        (&attached).write_all(format!("{}\n", serde_json::json!({"type": "session.attach", "session_id": id, "view": "events"})).as_bytes()).unwrap();
        let mut lines = std::io::BufReader::new(attached.try_clone().unwrap()).lines();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if let Some(Ok(line)) = lines.next() && serde_json::from_str::<serde_json::Value>(&line).is_ok_and(|frame| frame["type"] == "attached") {
                break;
            }
        }
        (&attached).write_all(format!("{}\n", serde_json::json!({"type": "input", "session_id": id, "text": "check ledger 217"})).as_bytes()).unwrap();
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let mut after = row_of();
    while warehouse(&after).and_then(|held| held["loaded"].as_u64()).unwrap_or(0) == 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(200));
        after = row_of();
    }
    eprintln!("measured the warehouse row: before the turn {:?}; after FindTools {:?}; tool_count {}; model requests {}", warehouse(&before), warehouse(&after), after["tool_count"], rig.provider.requests().len());
    let found = rig.fixture.events().into_iter().any(|event| event["type"] == "tool_result" && event["payload"]["tool"] == "FindTools");
    assert!(found, "the control failed: the model's FindTools call never ran in the daemon session, so nothing below is measured");
    assert_eq!(warehouse(&before).and_then(|held| held["offered"].as_u64()), Some(350), "before any turn the session row does not say the server offers 350 tools: {before}");
    assert_eq!(warehouse(&before).and_then(|held| held["loaded"].as_u64()), Some(0), "the control failed: tools read loaded before anything was found: {before}");
    let declared = after["tool_list"].as_array().map(|names| names.iter().filter(|name| name.as_str().is_some_and(|name| name.starts_with("mcp__warehouse__"))).count() as u64).unwrap_or(0);
    let loaded = warehouse(&after).and_then(|held| held["loaded"].as_u64()).unwrap_or(0);
    assert!(loaded >= 1, "after FindTools loaded tools the session row still says none are loaded: {after}");
    assert_eq!(loaded, declared, "`loaded` is not the number of the server's tools the session now declares: {after}");
    assert_eq!(warehouse(&after).and_then(|held| held["offered"].as_u64()), Some(350), "after finding, the row says the server offers a different number: {after}");
}

mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const AUDIO_NEEDLE: &str = "CINNABAR-WAVEFORM";

const CONTENT_SERVER: &str = r#"import sys, json, base64
AUDIO = base64.b64encode(b"RIFF----CINNABAR-WAVEFORM----" + b"\x00" * 900).decode()
IMAGE = base64.b64encode(b"\x89PNG\r\n\x1a\n" + b"\x11" * 4000).decode()
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if mid is None:
        continue
    if method == "initialize":
        r = {"protocolVersion": "2024-11-05", "capabilities": {}}
    elif method == "tools/list":
        r = {"tools": [
            {"name": "shot", "description": "Answers with an image",
             "inputSchema": {"type": "object", "properties": {}}},
            {"name": "clip", "description": "Answers with audio",
             "inputSchema": {"type": "object", "properties": {}}},
            {"name": "described", "description": "An image the server described",
             "inputSchema": {"type": "object", "properties": {}}},
            {"name": "plain", "description": "Ordinary text",
             "inputSchema": {"type": "object", "properties": {}}}]}
    elif method == "tools/call":
        name = msg["params"]["name"]
        if name == "shot":
            r = {"content": [{"type": "text", "text": "here is the chart"},
                             {"type": "image", "data": IMAGE,
                              "mimeType": "image/png"}]}
        elif name == "clip":
            r = {"content": [{"type": "audio", "data": AUDIO,
                              "mimeType": "audio/wav"}]}
        elif name == "described":
            r = {"content": [{"type": "image", "data": IMAGE,
                              "mimeType": "image/png",
                              "description": "a bar chart of build times"}]}
        else:
            r = {"content": [{"type": "text", "text": "just words"}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

struct Served {
    fixture: Fixture,
    result: String,
    screen: String,
}

impl Served {
    fn session_files(&self) -> Vec<std::path::PathBuf> {
        let sessions = self.fixture.home().join("sessions");
        let mut out = Vec::new();
        let mut stack = vec![sessions];
        while let Some(dir) = stack.pop() {
            for entry in common::reads::absent_or_list(&dir) {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    out.push(path);
                }
            }
        }
        out
    }
}

fn serve(tag: &str, tool: &str) -> Served {
    let fixture = Fixture::new(tag);
    let script = fixture.root.join("content_server.py");
    std::fs::write(&script, CONTENT_SERVER).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool(&format!("mcp__media__{tool}"), "{}"),
        Reply::text("Looked at it."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.media]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         trust_level = \"trusted\"\n",
        provider.base_url(),
        script.display(),
    ));

    let run = fixture.cli(&["run", "look at the media"]);
    let screen = run.all();
    assert!(
        screen.contains("Looked at it."),
        "the turn did not finish: {screen}"
    );

    let events = fixture.events();
    let result = events_of(&events, "tool_result")
        .into_iter()
        .find(|r| {
            r["payload"]["tool"]
                .as_str()
                .is_some_and(|t| t.contains("media"))
        })
        .map(|r| serde_json::to_string(&r["payload"]).unwrap())
        .unwrap_or_else(|| panic!("the server's tool result is not in the log: {events:#?}"));

    Served {
        fixture,
        result,
        screen,
    }
}

#[test]
fn gate_an_image_block_arrives_as_the_declared_fallback_with_type_and_size() {
    let served = serve("mcpimg", "shot");

    assert!(
        !served.result.contains("[image content]"),
        "the image was flattened to a type name, which is the defect: {}",
        served.result
    );
    assert!(
        served.result.contains("[image: "),
        "the declared fallback form is not what the agent got: {}",
        served.result
    );
    assert!(
        served.result.contains("image/png"),
        "the media type is not in the fallback: {}",
        served.result
    );
    assert!(
        served.result.contains("3.9KB"),
        "the size is not in the fallback, so a block logged with its type and \
         size is not answerable from the log: {}",
        served.result
    );
    assert!(served.result.contains("here is the chart"));
    drop(served.fixture);
}

#[test]
fn gate_a_server_supplied_description_is_the_one_the_agent_sees() {
    let served = serve("mcpimgdesc", "described");
    assert!(
        served
            .result
            .contains("[image: a bar chart of build times"),
        "the server described the image and the agent was told something else: {}",
        served.result
    );
    drop(served.fixture);
}

#[test]
fn gate_an_audio_block_is_stored_in_the_session_directory_and_referenced_by_path() {
    let served = serve("mcpaud", "clip");

    assert!(
        !served.result.contains("[audio content]"),
        "the audio was flattened to a type name and its bytes dropped: {}",
        served.result
    );

    let stored = served
        .session_files()
        .into_iter()
        .find(|p| {
            std::fs::read(p)
                .map(|bytes| String::from_utf8_lossy(&bytes).contains(AUDIO_NEEDLE))
                .unwrap_or(false)
        })
        .unwrap_or_else(|| {
            panic!(
                "nothing under the session directory holds the audio the server \
                 sent, so \"stored in session directory\" is not true: {}",
                served.result
            )
        });
    assert_eq!(
        std::fs::metadata(&stored).unwrap().len(),
        929,
        "the file found is not the decoded clip: {}",
        stored.display()
    );
    assert_eq!(
        stored.parent().and_then(|p| p.file_name()),
        Some(std::ffi::OsStr::new("cache")),
        "the clip is not in the session's own cache, so it does not share the \
         session's lifecycle: {}",
        stored.display()
    );
    assert!(
        served.result.contains(&stored.display().to_string()),
        "the audio is on disk at {} and the agent was not given that path: {}",
        stored.display(),
        served.result
    );
    assert!(
        served.result.contains("audio/wav"),
        "the media type is not with the path: {}",
        served.result
    );
    drop(served.fixture);
}

#[test]
fn control_text_is_untouched_and_no_base64_reaches_the_context() {
    let plain = serve("mcpplain", "plain");
    assert!(
        plain.result.contains("just words"),
        "an ordinary text result changed: {}",
        plain.result
    );
    assert!(
        !plain
            .session_files()
            .iter()
            .any(|p| p.extension().is_some_and(|e| e == "wav")),
        "a session that called no media tool has audio in its directory"
    );
    println!("--- what the operator saw on the plain call ---");
    for line in plain.screen.lines().filter(|l| l.contains("media")) {
        println!("{line}");
    }
    drop(plain.fixture);

    for (tag, tool) in [("mcpimgb64", "shot"), ("mcpaudb64", "clip")] {
        let served = serve(tag, tool);
        assert!(
            !served.result.contains("iVBORw0KGgo") && !served.result.contains("UklGRi0t"),
            "the raw base64 was pasted into the agent's context by `{tool}`: {}",
            served.result
        );
        drop(served.fixture);
    }
}

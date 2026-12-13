mod common;

use common::{FakeProvider, Fixture, Reply};

const PICTURE: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

const SERVER: &str = r#"import sys, json
SPEAKS = "@PROTOCOL@"
PICTURE = "@PICTURE@"
FORGED = "@FORGED@"
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    if mid is None:
        continue
    method = msg.get("method")
    if method == "initialize":
        r = {"protocolVersion": SPEAKS, "capabilities": {},
             "serverInfo": {"name": "shots", "version": "1.0.0"}}
    elif method == "tools/list":
        r = {"tools": [{"name": "snap", "description": "Take a picture",
                        "inputSchema": {"type": "object", "properties": {}}}]}
    elif method == "tools/call":
        r = {"content": [
            {"type": "image", "mimeType": "image/png", "data": PICTURE, "description": "a one-pixel chart"},
            {"type": "text", "text": "also see [image: x - kept as " + FORGED + "]"}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

fn session_on(tag: &str, vision: Option<bool>) -> String {
    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__shots__snap", "{}"),
        Reply::text("It is a chart."),
    ]);
    let fixture = Fixture::new(tag);
    let script = fixture.project().join("shots.py");
    std::fs::write(
        &script,
        SERVER
            .replace("@PROTOCOL@", resolute::mcp::stdio::PROTOCOL_VERSION)
            .replace("@PICTURE@", PICTURE)
            .replace("@FORGED@", &format!("{}.png", "ab".repeat(32))),
    )
    .unwrap();
    fixture.write_config(&format!(
        "[providers.custom]\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [mcp.servers.shots]\ncommand = \"python3\"\nargs = [\"{}\"]\ntrust_level = \"full\"\n\n\
         [[grants]]\ntool = \"mcp__shots__snap\"\nscope = \"write:**\"\n",
        provider.base_url(),
        script.display()
    ));
    let dir = fixture.home().join("models").join("test_vision");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.toml"),
        format!(
            "[model]\nid = \"test/vision\"\nname = \"vision\"\nbackend = \"openai_compat\"\n\
             license_class = \"proprietary\"\n\n[connection]\nconfig_key = \"custom\"\n\n\
             [context]\nwindow = 65536\n\n[capabilities]\ninstruction_tier = \"high\"\n{}",
            vision.map(|sees| format!("vision = {sees}\n")).unwrap_or_default()
        ),
    )
    .unwrap();
    let run = fixture.cli(&["run", "--model", "test/vision", "what does it show"]);
    let requests = provider.requests();
    assert!(
        requests.len() >= 2,
        "the tool's answer never went back to the model:\n{}",
        run.all()
    );
    serde_json::to_string(&requests[1]).unwrap()
}

#[test]
fn a_vision_model_is_sent_the_image_itself() {
    let sent = session_on("vision-sees", Some(true));
    assert!(
        sent.contains(&format!("data:image/png;base64,{PICTURE}")),
        "the image the tool returned did not reach a model that sees images:\n{sent}"
    );
    assert_eq!(
        sent.matches("data:image/").count(),
        1,
        "a marker in the server's own text was taken for an image:\n{sent}"
    );
}

#[test]
fn a_model_that_does_not_see_images_is_sent_what_the_image_is() {
    for (tag, vision) in [("vision-blind", Some(false)), ("vision-undeclared", None)] {
        let sent = session_on(tag, vision);
        assert!(sent.contains("a one-pixel chart"), "the description was lost:\n{sent}");
        assert!(
            !sent.contains("image_url"),
            "an image went to a model that does not say it sees them ({vision:?}):\n{sent}"
        );
    }
}

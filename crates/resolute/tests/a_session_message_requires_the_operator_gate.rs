mod common;
use common::{Fixture, FakeProvider, Reply};
fn install_agent(fixture: &Fixture, name: &str) {
    let dir = fixture.root.join(format!("pkg-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\n\
             persona = \"{name} validates every source before surfacing a claim.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();
    let installed = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
}


#[test]
fn a_model_message_without_an_agent_needs_approval_and_names_its_session() {
    for (tag, answer, permitted, posture) in [("once", "y\n", true, ""), ("denied", "n\n", false, ""), ("standing-denied", "n\n", false, "[[grants]]\ntool = \"SendMessage\"\nscope = \"write:**\"\n")] {
        let provider = FakeProvider::start(vec![Reply::tool("SendMessage", &serde_json::json!({"recipient":"scout","message_type":"status","content":"Review the cobalt table."}).to_string()), Reply::text("Finished.")]);
        let fixture = Fixture::new(&format!("approved-message-{tag}"));
        fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n{posture}", provider.base_url()));
        install_agent(&fixture, "scout");
        let run = fixture.cli_stdin(&["run", "review the table"], answer);
        let mut asked = Vec::new();
        let mut sent = Vec::new();
        let mut grants = Vec::new();
        for entry in common::reads::absent_or_list(&fixture.home().join("sessions")) {
            if !entry.path().is_dir() { continue; }
            for line in common::reads::absent_or_read(&entry.path().join("events.jsonl")).lines() {
                let event: serde_json::Value = serde_json::from_str(line).unwrap();
                if event["type"] == "perm_request" && event["payload"]["tool"] == "SendMessage" { asked.push(event.clone()); }
                if event["type"] == "perm_grant" && event["payload"]["tool"] == "SendMessage" { grants.push(event.clone()); }
                if event["type"] == "agent_message" { sent.push(event); }
            }
        }
        assert_eq!(asked.len(), 1, "{tag}: no individual permission question: {}", run.all());
        assert_eq!(asked[0]["payload"]["action_class"], "write", "{tag}: operator authority was classified as neutral");
        let queue = common::reads::absent_or_read(&fixture.home().join("agents/scout/message_queue.jsonl"));
        if permitted {
            assert_eq!(sent.len(), 1, "{tag}: the delivered message was not recorded: {}", run.all());
            let session = sent[0]["session_id"].as_str().or_else(|| sent[0]["session"].as_str()).unwrap();
            let grant = grants.iter().find(|grant| grant["payload"]["decision"] == "granted").expect("the individual permission was not recorded");
            let by = grant["payload"]["operator"].as_str().unwrap();
            let label = format!("model in session {session} (individual permission from {by})");
            assert_eq!(sent[0]["payload"]["sender"], label);
            assert_eq!(sent[0]["payload"]["approval"]["kind"], "individual");
            assert!(queue.contains("Review the cobalt table."));
            let queued = resolute::agents::bus::Queue::load(&resolute::storage::Layout::at(fixture.home()), "scout");
            assert_eq!(queued.messages.len(), 1);
            assert_eq!(resolute::agents::wake::said_in(&queued.messages[0]), format!("Message from {label}: Review the cobalt table."));
        } else {
            assert!(sent.is_empty() && queue.is_empty(), "{tag}: denied message was delivered");
        }
        eprintln!("{tag}: recipient and body asked; send {}", if permitted {"approved and attributed to its session"} else {"refused without delivery"});
    }
}

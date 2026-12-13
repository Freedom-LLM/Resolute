mod common;

use common::{FakeProvider, Fixture, Reply};

fn session_with(tag: &str, replies: Vec<Reply>, answers: Option<&str>) -> (Fixture, FakeProvider, common::Run) {
    let provider = FakeProvider::start(replies);
    let fixture = Fixture::new(tag);
    std::fs::write(fixture.project().join("first.txt"), "first, as the operator left it").unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        provider.base_url()
    ));
    let run = match answers {
        Some(answers) => fixture.cli_stdin(&["run", "--no-setup", "--answers-on-stdin", "write the file, then undo it"], answers),
        None => fixture.cli_stdin(&["run", "--no-setup", "write the file"], ""),
    };
    (fixture, provider, run)
}

fn read(fixture: &Fixture, name: &str) -> String {
    std::fs::read_to_string(fixture.project().join(name)).unwrap()
}

fn results_of(fixture: &Fixture, tool: &str) -> Vec<serde_json::Value> {
    fixture.events().into_iter().filter(|event| event["type"] == "tool_result" && event["payload"]["tool"] == tool).collect()
}

#[test]
fn an_agent_lists_its_writes_and_undoes_its_own_write_once() {
    let (fixture, provider, run) = session_with(
        "agent-undo",
        vec![
            Reply::tool("Write", "{\"path\":\"first.txt\",\"content\":\"first, written by the session\"}"),
            Reply::tool("Snapshot", "{\"action\":\"writes\"}"),
            Reply::tool("Snapshot", "{\"action\":\"undo\",\"file\":\"first.txt\"}"),
            Reply::tool("Snapshot", "{\"action\":\"undo\",\"file\":\"first.txt\"}"),
            Reply::text("Undone."),
        ],
        Some("y\ny\ny\n"),
    );
    assert!(run.all().contains("Undone."), "the session did not finish, so nothing is measured:\n{}", run.all());
    assert_eq!(read(&fixture, "first.txt"), "first, as the operator left it", "the agent's undo did not put the file back:\n{}", run.all());

    let snapshots = results_of(&fixture, "Snapshot");
    assert_eq!(snapshots.len(), 3, "the three Snapshot calls did not all answer: {snapshots:#?}");
    let listed = snapshots[0]["payload"]["result"]["writes"].as_array().cloned().unwrap_or_default();
    assert!(
        listed.len() == 1 && listed[0]["tool"] == "Write" && listed[0]["files"][0].as_str().is_some_and(|file| file.ends_with("first.txt")) && listed[0]["undone"] == false,
        "the agent's list of its own writes does not hold the write it made: {listed:?}"
    );
    let restored = &snapshots[1]["payload"]["result"]["restored"];
    assert!(restored[0]["file"].as_str().is_some_and(|file| file.ends_with("first.txt")), "the undo does not say what it restored: {:#?}", snapshots[1]);
    assert!(snapshots[1]["payload"]["result"].get("files_written").is_none(), "an undo was recorded as a write of its own, so it could be undone in turn");

    let logged: Vec<serde_json::Value> = fixture.events().into_iter().filter(|event| event["type"] == "file_restored").collect();
    assert_eq!(logged.len(), 1, "the agent's undo was not logged once as a file restored: {logged:#?}");
    assert_eq!(logged[0]["payload"]["restored_from_seq"], listed[0]["seq"], "the restore names a different write than the one listed");

    let again = snapshots[2]["payload"].to_string();
    assert!(again.contains("no write to") && again.contains("not undone already"), "a second undo of the same write was not refused: {again}");
    let told = serde_json::to_string(&provider.requests()).unwrap();
    assert!(told.contains("Undid write at seq"), "the model was not told what its undo restored");

    let operator = fixture.cli(&["undo", listed[0]["seq"].as_u64().unwrap().to_string().as_str(), "--session", fixture.events()[0]["session"].as_str().unwrap()]);
    assert!(operator.all().contains("already undone"), "the operator's undo does not see the agent's restore:\n{}", operator.all());
}

#[test]
fn an_agent_cannot_undo_over_a_change_its_log_did_not_make() {
    let provider = FakeProvider::start_holding(
        vec![
            Reply::tool("Write", "{\"path\":\"first.txt\",\"content\":\"first, written by the session\"}"),
            Reply::tool("Snapshot", "{\"action\":\"undo\",\"file\":\"first.txt\"}"),
            Reply::text("Tried."),
        ],
        1,
        std::time::Duration::from_secs(4),
    );
    let fixture = Fixture::new("agent-undo-outside");
    let file = fixture.project().join("first.txt");
    std::fs::write(&file, "first, as the operator left it").unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        provider.base_url()
    ));
    let outside = {
        let file = file.clone();
        std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while std::time::Instant::now() < deadline {
                if common::reads::absent_or_read(&file) == "first, written by the session" {
                    std::fs::write(&file, "first, changed where the log cannot see").unwrap();
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            false
        })
    };
    let run = fixture.cli_stdin(&["run", "--no-setup", "--answers-on-stdin", "write the file, then undo it"], "y\n");
    assert!(outside.join().unwrap(), "control: the session never wrote the file, so nothing changed it from outside:\n{}", run.all());
    assert!(run.all().contains("Tried."), "the session did not finish:\n{}", run.all());
    assert_eq!(
        read(&fixture, "first.txt"),
        "first, changed where the log cannot see",
        "the agent's undo overwrote a change its session's log does not hold:\n{}",
        run.all()
    );
    let refused = results_of(&fixture, "Snapshot").first().map(|event| event["payload"].to_string()).unwrap_or_default();
    assert!(
        refused.contains("Nothing was restored") && refused.contains("the operator's decision"),
        "the refusal does not say nothing was restored and whose decision an overwrite is: {refused}\n{}",
        run.all()
    );
    assert!(fixture.events().iter().all(|event| event["type"] != "file_restored"), "a refused undo logged a restore");
}

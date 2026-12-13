mod common;

use common::{FakeProvider, Fixture, Reply};

#[test]
fn an_undo_restores_the_file_its_own_call_wrote_when_a_provider_reuses_call_ids() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"first.txt\",\"content\":\"first, written by the session\"}"),
        Reply::tool("Write", "{\"path\":\"second.txt\",\"content\":\"second, written by the session\"}"),
        Reply::text("Both written."),
    ]);
    let fixture = Fixture::new("undo-reused-ids");
    std::fs::write(fixture.project().join("first.txt"), "first, as the operator left it").unwrap();
    std::fs::write(fixture.project().join("second.txt"), "second, as the operator left it").unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        provider.base_url()
    ));
    let run = fixture.cli_stdin(&["run", "--no-setup", "write both files"], "");
    assert!(run.all().contains("Both written."), "the control failed:\n{}", run.all());
    let events = fixture.events();
    let ids: Vec<&str> = events.iter().filter(|e| e["type"] == "tool_call").filter_map(|e| e["payload"]["call_id"].as_str()).collect();
    assert_eq!(ids.len(), 2, "the control failed: {ids:?}");
    assert_eq!(ids[0], ids[1], "the control failed: this provider did not reuse its call id, so nothing here is tested: {ids:?}");
    let second_write = events
        .iter()
        .filter(|e| e["type"] == "tool_result")
        .nth(1)
        .and_then(|e| e["seq"].as_u64())
        .expect("the second write's result");
    let session = events[0]["session"].as_str().unwrap().to_string();

    let undone = fixture.cli(&["undo", &second_write.to_string(), "--session", &session]);
    println!("undo:\n{}", undone.all());
    let first = std::fs::read_to_string(fixture.project().join("first.txt")).unwrap();
    let second = std::fs::read_to_string(fixture.project().join("second.txt")).unwrap();
    println!("first.txt: {first}\nsecond.txt: {second}");
    assert_eq!(second, "second, as the operator left it", "undoing the second write did not restore the file it wrote:\n{}", undone.all());
    assert_eq!(first, "first, written by the session", "undoing the second write changed a file the first call wrote");
}

#[test]
fn a_write_whose_call_id_a_later_undone_write_reused_can_still_be_undone() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"first.txt\",\"content\":\"first, written by the session\"}"),
        Reply::tool("Write", "{\"path\":\"second.txt\",\"content\":\"second, written by the session\"}"),
        Reply::text("Both written."),
    ]);
    let fixture = Fixture::new("undo-reused-ids-both");
    std::fs::write(fixture.project().join("first.txt"), "first, as the operator left it").unwrap();
    std::fs::write(fixture.project().join("second.txt"), "second, as the operator left it").unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        provider.base_url()
    ));
    let run = fixture.cli_stdin(&["run", "--no-setup", "write both files"], "");
    assert!(run.all().contains("Both written."), "the control failed:\n{}", run.all());
    let events = fixture.events();
    let ids: Vec<&str> = events.iter().filter(|e| e["type"] == "tool_call").filter_map(|e| e["payload"]["call_id"].as_str()).collect();
    assert!(ids.len() == 2 && ids[0] == ids[1], "the control failed: this provider did not reuse its call id: {ids:?}");
    let results: Vec<u64> = events.iter().filter(|e| e["type"] == "tool_result").filter_map(|e| e["seq"].as_u64()).collect();
    let session = events[0]["session"].as_str().unwrap().to_string();
    let second = fixture.cli(&["undo", &results[1].to_string(), "--session", &session]);
    assert!(second.all().contains("restored"), "the control failed: the second write was not undone:\n{}", second.all());
    let first = fixture.cli(&["undo", &results[0].to_string(), "--session", &session]);
    println!("undo of the first write:\n{}", first.all());
    assert_eq!(
        std::fs::read_to_string(fixture.project().join("first.txt")).unwrap(),
        "first, as the operator left it",
        "the first write was refused as already undone because the second write, which reused its call id, was:\n{}",
        first.all()
    );
    assert_eq!(std::fs::read_to_string(fixture.project().join("second.txt")).unwrap(), "second, as the operator left it");
}

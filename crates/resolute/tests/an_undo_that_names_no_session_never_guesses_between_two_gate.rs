mod common;

use common::{FakeProvider, Fixture, Reply};

fn write_one(fixture: &Fixture, name: &str) -> (String, u64) {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &serde_json::json!({"path": name, "content": format!("{name}, written by the session")}).to_string()),
        Reply::text("Written."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        provider.base_url()
    ));
    let run = fixture.cli_stdin(&["run", "--no-setup", &format!("write {name}")], "");
    assert!(run.all().contains("Written."), "the control failed:\n{}", run.all());
    let events = fixture.events();
    let write = events.iter().find(|e| e["type"] == "tool_result").and_then(|e| e["seq"].as_u64()).expect("the write's result");
    (events[0]["session"].as_str().unwrap().to_string(), write)
}

#[test]
fn an_undo_with_no_session_refuses_when_two_sessions_of_the_project_wrote_at_that_seq() {
    let fixture = Fixture::new("undo-two-sessions");
    std::fs::write(fixture.project().join("mine.txt"), "mine, as the operator left it").unwrap();
    std::fs::write(fixture.project().join("theirs.txt"), "theirs, as the operator left it").unwrap();

    let (alone, seq) = write_one(&fixture, "mine.txt");
    let control = fixture.cli(&["undo", &seq.to_string()]);
    println!("one session:\n{}", control.all());
    assert!(control.ok && control.all().contains(&alone), "the control: with one session, undo without --session did not undo it:\n{}", control.all());
    assert_eq!(std::fs::read_to_string(fixture.project().join("mine.txt")).unwrap(), "mine, as the operator left it");

    let (mine, mine_seq) = write_one(&fixture, "mine.txt");
    let (theirs, theirs_seq) = write_one(&fixture, "theirs.txt");
    assert_eq!(mine_seq, theirs_seq, "the control: the two sessions did not write at the same seq, so nothing here is tested");
    let guessed = fixture.cli(&["undo", &mine_seq.to_string()]);
    println!("two sessions:\n{}", guessed.all());
    assert!(!guessed.ok, "an undo naming no session went ahead with two sessions to choose from:\n{}", guessed.all());
    assert!(guessed.all().contains(&mine) && guessed.all().contains(&theirs), "the refusal does not list both sessions:\n{}", guessed.all());
    assert_eq!(std::fs::read_to_string(fixture.project().join("mine.txt")).unwrap(), "mine.txt, written by the session");
    assert_eq!(std::fs::read_to_string(fixture.project().join("theirs.txt")).unwrap(), "theirs.txt, written by the session", "the newer session's write was undone on a guess");

    let chosen = fixture.cli(&["undo", &mine_seq.to_string(), "--session", &mine]);
    assert!(chosen.ok, "{}", chosen.all());
    assert_eq!(std::fs::read_to_string(fixture.project().join("mine.txt")).unwrap(), "mine, as the operator left it");
    assert_eq!(std::fs::read_to_string(fixture.project().join("theirs.txt")).unwrap(), "theirs.txt, written by the session");
}

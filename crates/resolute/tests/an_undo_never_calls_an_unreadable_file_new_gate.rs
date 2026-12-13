mod common;

use common::{FakeProvider, Fixture, Reply};
use std::os::unix::fs::PermissionsExt;

fn config(provider: &FakeProvider, tool: &str) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[[grants]]\ntool = \"{tool}\"\nscope = \"write:./**\"\n",
        provider.base_url()
    )
}

fn unreadable(fixture: &Fixture, name: &str, body: &str) -> std::path::PathBuf {
    let path = fixture.project().join(name);
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o200)).unwrap();
    path
}

fn readable_again(path: &std::path::Path) -> String {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    common::reads::must_read(path)
}

#[test]
fn a_write_over_a_file_it_cannot_read_is_refused_rather_than_recorded_as_new() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"notes.txt\",\"content\":\"replaced by the session\\n\"}"),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("write-over-unreadable");
    fixture.write_config(&config(&provider, "Write"));
    let path = unreadable(&fixture, "notes.txt", "kept by the operator\n");
    let run = fixture.cli_stdin(&["run", "--no-setup", "rewrite the notes"], "");
    let left = readable_again(&path);
    assert!(provider.requests().len() >= 2, "the control failed: the Write was never answered:\n{}", run.all());
    let told = provider.requests()[1].to_string();
    assert_eq!(left, "kept by the operator\n", "a Write over a file it could not read replaced it and recorded it as new, so undo would delete it:\n{}", run.all());
    assert!(told.contains("cannot be read"), "the agent was not told the file could not be read: {told}");
}

#[test]
fn undo_of_a_shell_write_whose_snapshot_failed_says_why_rather_than_not_a_write() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"echo replaced by the session > out.txt\"}"),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("shell-write-unkept");
    fixture.write_config(&config(&provider, "Bash"));
    let path = unreadable(&fixture, "out.txt", "kept by the operator\n");
    let run = fixture.cli_stdin(&["run", "--no-setup", "rewrite the output"], "");
    let events = fixture.events();
    let session = events[0]["session"].as_str().unwrap().to_string();
    let result = events.iter().find(|e| e["type"] == "tool_result" && e["payload"]["tool"] == "Bash").and_then(|e| e["seq"].as_u64());
    let Some(result) = result else { panic!("the control failed: the shell command did not run:\n{}", run.all()) };
    let written = readable_again(&path);
    assert_eq!(written, "replaced by the session\n", "the control failed: the shell command did not write the file:\n{}", run.all());
    let _ = fixture.cli(&["end", &session]);
    let ended = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let undone = loop {
        let tried = fixture.cli(&["undo", &result.to_string(), "--session", &session]);
        if !tried.all().contains("is running") || std::time::Instant::now() > ended {
            break tried;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    let said = undone.all();
    assert!(!said.contains("is not a write"), "a shell write whose snapshot could not be taken was called not a write:\n{said}");
    assert!(said.contains("could not be kept"), "undo did not say what the file held before could not be kept:\n{said}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "replaced by the session\n", "undo changed a file it could not restore:\n{said}");
}

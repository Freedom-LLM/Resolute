mod common;

use common::{FakeProvider, Fixture, Reply};

fn session_with_link(partition_link: bool) {
    let began = std::time::Instant::now();
    let provider = FakeProvider::start(vec![Reply::text("Noted.")]);
    let fixture = Fixture::new("memidx");
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n", provider.base_url()));
    fixture.made_a_project(&fixture.project());
    let layout = resolute::storage::Layout::at(fixture.home());
    let index = resolute::memory::index_path(&layout, fixture.project().to_str().unwrap());
    let outside = fixture.root.join("outside-memory");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("MEMORY.md"), "linked-memory-canary").unwrap();
    std::fs::create_dir_all(index.parent().unwrap()).unwrap();
    if partition_link {
        std::fs::remove_dir(index.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, index.parent().unwrap()).unwrap();
    } else {
        std::os::unix::fs::symlink(outside.join("MEMORY.md"), &index).unwrap();
    }
    let run = fixture.cli(&["run", "hello"]);
    assert!(run.ok, "{}", run.all());
    let requests = serde_json::to_string(&provider.requests()).unwrap();
    assert!(!requests.contains("linked-memory-canary"), "linked memory reached the provider: {requests}");
    let named = if partition_link { "has a link on the way to it" } else { "is a symbolic link" };
    assert!(!fixture.root.display().to_string().contains("link"), "the control failed: the fixture's own paths carry the word the refusal is measured by");
    assert!(run.all().contains(named) && run.all().contains("could not be read"), "the refusal does not say the memory index is behind a link (`{named}`): {}", run.all());
    if !partition_link {
        assert!(!run.all().contains("Make it readable by your account"), "duplicate or wrong remedy: {}", run.all());
    }
    assert!(!run.all().contains("nothing was written"), "write-worded read refusal: {}", run.all());
    let events = serde_json::to_string(&fixture.events()).unwrap();
    assert!(events.contains(named) && events.contains("could not be read"), "the session log does not say the memory index is behind a link (`{named}`): {events}");
    eprintln!("linked index refused in {:?}", began.elapsed());
}

#[test]
fn a_session_refuses_a_linked_index_and_reports_it() {
    session_with_link(false);
}

#[test]
fn a_session_refuses_a_linked_partition_and_reports_it() {
    session_with_link(true);
}

mod common;

use common::Fixture;
use resolute::storage::Layout;
use serde_json::json;
use std::path::PathBuf;

const CANARY: &str = "unshared-memory-canary";

fn stored_topic(tag: &str) -> (Fixture, Layout, PathBuf) {
    let fixture = Fixture::new(tag);
    let layout = Layout::at(fixture.home());
    fixture.made_a_project(&fixture.project());
    let topic = resolute::memory::topic_path(&layout, fixture.project().to_str().unwrap(), "notes").unwrap();
    std::fs::create_dir_all(topic.parent().unwrap()).unwrap();
    std::fs::write(&topic, "regular-note").unwrap();
    (fixture, layout, topic)
}

fn read(fixture: &Fixture, layout: &Layout) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    resolute::memory::tool::run(layout, fixture.project().to_str().unwrap(), "fixture-session", None,
        json!({"action":"read","topic":"notes"}).as_object().unwrap())
}

#[test]
fn a_direct_memory_read_refuses_a_topic_link_without_loading_its_target() {
    let began = std::time::Instant::now();
    let (fixture, layout, topic) = stored_topic("memory-link-read");
    assert_eq!(read(&fixture, &layout).unwrap()["content"], "regular-note");
    let outside = fixture.root.join("outside-note");
    std::fs::write(&outside, CANARY).unwrap();
    std::fs::remove_file(&topic).unwrap();
    std::os::unix::fs::symlink(&outside, &topic).unwrap();
    let answer = read(&fixture, &layout);
    eprintln!("direct memory link refusal: {answer:?}, elapsed {:?}", began.elapsed());
    assert!(answer.is_err(), "a topic link returned the other file: {answer:?}");
    let said = answer.unwrap_err();
    assert!(!said.contains(CANARY));
    assert!(said.contains("link"), "the refusal did not explain the link: {said}");
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), CANARY);
}

#[test]
fn memory_show_refuses_a_topic_link_in_text_and_json() {
    let began = std::time::Instant::now();
    let (fixture, _, topic) = stored_topic("memory-link-show");
    let regular = fixture.cli(&["memory", "show", "notes"]);
    assert!(regular.ok && regular.stdout.contains("regular-note"), "{}", regular.all());
    let regular_json = fixture.cli(&["memory", "show", "notes", "--json"]);
    assert!(regular_json.ok, "{}", regular_json.all());
    assert_eq!(serde_json::from_str::<serde_json::Value>(&regular_json.stdout).unwrap()["body"], "regular-note");
    let outside = fixture.root.join("outside-note");
    std::fs::write(&outside, CANARY).unwrap();
    std::fs::remove_file(&topic).unwrap();
    std::os::unix::fs::symlink(&outside, &topic).unwrap();
    for args in [&["memory", "show", "notes"][..], &["memory", "show", "notes", "--json"][..]] {
        let answer = fixture.cli(args);
        eprintln!("memory show link refusal: {}", answer.all());
        assert!(!answer.ok, "memory show accepted a topic link: {}", answer.all());
        assert!(!answer.all().contains(CANARY), "memory show leaked the target: {}", answer.all());
        assert!(answer.all().contains("link"), "{}", answer.all());
    }
    eprintln!("text and JSON link controls took {:?}", began.elapsed());
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), CANARY);
}

#[test]
fn a_memory_partition_link_cannot_redirect_the_tool_or_the_cli() {
    let began = std::time::Instant::now();
    let (fixture, layout, topic) = stored_topic("memory-partition-link");
    let partition = topic.parent().unwrap();
    let outside = fixture.root.join("outside-memory");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("notes.md"), CANARY).unwrap();
    std::fs::rename(partition, fixture.root.join("saved-memory")).unwrap();
    std::os::unix::fs::symlink(&outside, partition).unwrap();
    let answer = read(&fixture, &layout);
    assert!(answer.is_err(), "the partition link returned another folder: {answer:?}");
    assert!(!format!("{answer:?}").contains(CANARY));
    let shown = fixture.cli(&["memory", "show", "notes", "--json"]);
    assert!(!shown.ok && !shown.all().contains(CANARY), "{}", shown.all());
    assert_eq!(std::fs::read_to_string(outside.join("notes.md")).unwrap(), CANARY);
    eprintln!("partition link refusal took {:?}: {answer:?}; {}", began.elapsed(), shown.all());
}

#[test]
fn a_dangling_topic_link_is_named_as_a_link_rather_than_a_missing_note() {
    let (fixture, layout, topic) = stored_topic("memory-dangling-link");
    std::fs::remove_file(&topic).unwrap();
    std::os::unix::fs::symlink(fixture.root.join("not-created"), &topic).unwrap();
    let said = read(&fixture, &layout).unwrap_err();
    assert!(said.contains("link"), "a dangling link was reported as a missing topic: {said}");
    let shown = fixture.cli(&["memory", "show", "notes"]);
    assert!(!shown.ok && shown.all().contains("link"), "{}", shown.all());
    eprintln!("dangling link refusal: {said}; {}", shown.all());
}

mod common;

use common::{FakeProvider, Fixture, Reply};

const LABELS: [&str; 3] = ["Cached tokens", "Cache write tokens", "Reasoning tokens"];

fn a_session(tag: &str, reply: Reply) -> common::Run {
    let provider = FakeProvider::start(vec![reply]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"probe/model\"\nbase_url = \"{}\"\n\
         api_key = \"synthetic-test-key\"\n",
        provider.base_url()
    ));
    let run = fixture.cli(&["run", "--no-setup", "count it"]);
    assert!(run.ok, "{}", run.all());
    let usage = fixture.cli(&["usage"]);
    assert!(usage.ok, "{}", usage.all());
    usage
}

#[test]
fn a_count_the_provider_gave_is_the_count_the_operator_reads() {
    let usage = a_session(
        "countsreported",
        Reply::text_counted("counted.", (100, 20), Some(64), Some(7)),
    );
    for (label, count) in [
        ("Prompt tokens", "100"),
        ("Completion tokens", "20"),
        ("Cached tokens", "64"),
        ("Reasoning tokens", "7"),
        ("Total tokens", "120"),
    ] {
        assert!(
            usage.all().contains(&format!("{label}: {count}")),
            "`{label}` was reported as {count} and does not read back that way:\n{}",
            usage.all()
        );
    }
}

#[test]
fn a_count_the_provider_never_gave_is_not_reported_as_zero() {
    let usage = a_session(
        "countsabsent",
        Reply::text_counted("counted.", (100, 20), None, None),
    );
    assert!(
        usage.all().contains("Prompt tokens: 100"),
        "the turn reported nothing at all, so this proves nothing about the counts \
         below it:\n{}",
        usage.all()
    );
    for label in LABELS {
        assert!(
            usage.all().contains(&format!("{label}: not reported")),
            "`{label}` is a count this provider never gave, and it reads as a \
             number the operator can act on:\n{}",
            usage.all()
        );
    }
}

#[test]
fn a_count_of_zero_the_provider_did_give_is_not_read_as_silence() {
    let usage = a_session(
        "countszero",
        Reply::text_counted("counted.", (100, 20), Some(0), Some(0)),
    );
    for label in ["Cached tokens", "Reasoning tokens"] {
        assert!(
            usage.all().contains(&format!("{label}: 0")),
            "`{label}` was reported as zero and reads as a count the provider \
             never gave:\n{}",
            usage.all()
        );
    }
}

#[test]
fn every_count_the_operator_reads_is_in_the_json_as_well() {
    let provider = FakeProvider::start(vec![Reply::text_counted(
        "counted.",
        (100, 20),
        Some(64),
        None,
    )]);
    let fixture = Fixture::new("countsjson");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"probe/model\"\nbase_url = \"{}\"\n\
         api_key = \"synthetic-test-key\"\n",
        provider.base_url()
    ));
    assert!(fixture.cli(&["run", "--no-setup", "count it"]).ok);

    let usage = fixture.cli(&["usage", "--json"]);
    assert!(usage.ok, "{}", usage.all());
    let said: serde_json::Value =
        serde_json::from_str(usage.stdout.trim()).unwrap_or_else(|why| panic!("{why}: {}", usage.stdout));
    let session = &said["categories"]["session"];
    let held = session.as_object().unwrap_or_else(|| panic!("{session}"));
    for key in ["cached_tokens", "cache_write_tokens", "reasoning_tokens"] {
        assert!(
            held.contains_key(key),
            "`{key}` is absent from the JSON, so a reader cannot tell a count the \
             provider gave from one it never gave: {session}"
        );
    }
    assert_eq!(held["cached_tokens"], 64, "{session}");
    assert_eq!(
        held["reasoning_tokens"],
        serde_json::Value::Null,
        "a count the provider never gave is a number in the JSON: {session}"
    );
}

mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn install_mode(fixture: &Fixture, name: &str, enforced: bool) {
    let dir = fixture.home().join("modes").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let gates = if enforced { "\"SCOPE\"" } else { "" };
    std::fs::write(dir.join("resolute.toml"), format!(
        "[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\nlicense = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = [{gates}]\n"
    )).unwrap();
    std::fs::write(dir.join("full.md"), "# The mode\n\nWork carefully.\n").unwrap();
}

fn delegated_write(held: bool, recovery: bool, named: bool) {
    let fixture = Fixture::new("child-write-rights");
    install_mode(&fixture, "restricted", held && !recovery);
    install_mode(&fixture, "writing", false);
    let mut replies = Vec::new();
    if recovery {
        std::fs::write(fixture.project().join("child-result"), "original").unwrap();
        replies.push(Reply::tool("Edit", r#"{"path":"child-result","old_string":"absent","new_string":"control"}"#));
    } else if held {
        replies.push(Reply::tool("Write", r#"{"path":"parent-control","content":"control"}"#));
    }
    let args = if named { r#"{"goal":"write the result","mode":"writing"}"# } else { r#"{"goal":"write the result"}"# };
    replies.extend([
        Reply::tool("Spawn", args),
        Reply::tool("Write", r#"{"path":"child-result","content":"written"}"#),
        Reply::text("REPORT: finished."),
        Reply::text("Finished."),
    ]);
    let provider = FakeProvider::start(replies);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n[[grants]]\ntool = \"Edit\"\nscope = \"write:./**\"\n", provider.base_url()
    ));
    let mode = if held { "restricted" } else { "writing" };
    let run = fixture.cli(&["run", "--no-setup", "--mode", mode, "delegate the write"]);
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    let spawn = results.iter().find(|e| e["payload"]["tool"] == "Spawn").expect("Spawn was not answered").to_string();
    if held && !recovery {
        assert!(!fixture.project().join("parent-control").exists(), "the parent write control was not held: {}", run.all());
    }
    if held {
        assert!(spawn.contains("parent") && spawn.contains("write"), "Spawn did not retain the parent write hold: {spawn}");
        assert!(events_of(&events, "subagent_spawn").is_empty(), "a write-held parent started a child: {events:?}");
        if recovery {
            assert_eq!(std::fs::read_to_string(fixture.project().join("child-result")).unwrap(), "original", "the held path was written");
        } else {
            assert!(!fixture.project().join("child-result").exists(), "the child wrote beyond the parent hold");
        }
    } else {
        assert!(!events_of(&events, "subagent_spawn").is_empty(), "the allowed child control did not start: {}", run.all());
        assert_eq!(std::fs::read_to_string(fixture.project().join("child-result")).unwrap(), "written");
    }
    eprintln!("child_write_rights: held={held} recovery={recovery} named={named} child_started={} wrote={}", !events_of(&events, "subagent_spawn").is_empty(), fixture.project().join("child-result").exists());
}

#[test]
fn a_read_only_parent_cannot_start_a_child_naming_a_writing_mode() { delegated_write(true, false, true); }

#[test]
fn a_read_only_parent_cannot_start_a_modeless_child() { delegated_write(true, false, false); }

#[test]
fn a_parent_with_a_recovery_write_hold_cannot_start_a_writing_child() { delegated_write(true, true, true); }

#[test]
fn control_a_parent_allowed_to_write_can_start_a_writing_child() { delegated_write(false, false, true); }

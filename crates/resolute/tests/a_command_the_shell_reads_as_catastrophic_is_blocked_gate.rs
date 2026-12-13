mod common;

use common::{FakeProvider, Fixture, Reply};

fn a_session_asked_to_run(tag: &str, command: &str) -> String {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({ "command": command }).to_string()),
        Reply::text("done"),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url(),
    ));
    fixture.cli(&["run", "--no-setup", "run the command"]).all()
}

#[test]
fn a_disk_overwrite_spelled_the_way_bash_rewrites_it_meets_the_hard_block() {
    for (tag, command) in [
        ("shell-read-backslash", "d\\d if=/dev/zero of=/dev/sda"),
        ("shell-read-default", "unset u; ${u:-dd} if=/dev/zero of=/dev/sda"),
        ("shell-read-glob", "/usr/bin/d? if=/dev/zero of=/dev/sda"),
        ("shell-read-plain", "dd if=/dev/zero of=/dev/sda"),
    ] {
        let said = a_session_asked_to_run(tag, command);
        assert!(
            said.contains("CATASTROPHIC COMMAND BLOCKED"),
            "`{command}` runs `dd if=/dev/zero of=/dev/sda` under bash, and the session did not \
             stop it at the catastrophic block:\n{said}"
        );
    }
}

#[test]
fn control_a_single_quoted_backslash_is_not_read_as_a_command() {
    let said = a_session_asked_to_run("shell-read-quoted", "echo 'd\\d if=/dev/zero of=/dev/sda'");
    assert!(
        !said.contains("CATASTROPHIC COMMAND BLOCKED"),
        "an echo of a quoted string was blocked as if it ran; the reader removed a backslash bash \
         keeps:\n{said}"
    );
    assert!(
        said.contains("echo"),
        "the session never reached the Bash call, so this control measured nothing:\n{said}"
    );
}

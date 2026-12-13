mod common;

use common::Fixture;
use std::os::unix::fs::PermissionsExt;

fn shut(path: &std::path::Path) {
    let mut perms = std::fs::metadata(path)
        .expect("the thing being shut is there")
        .permissions();
    perms.set_mode(0o000);
    std::fs::set_permissions(path, perms).expect("shutting it");
}

fn open_again(path: &std::path::Path, mode: u32) {
    let mut perms = std::fs::metadata(path)
        .expect("the thing being opened is there")
        .permissions();
    perms.set_mode(mode);
    let _ = std::fs::set_permissions(path, perms);
}

#[test]
fn a_key_store_nobody_can_read_is_not_a_machine_that_trusts_nobody() {
    let fixture = Fixture::new("shutkeys");
    fixture.write_config("");
    let keys = fixture.home().join("keys");
    std::fs::create_dir_all(&keys).expect("a key directory");
    std::fs::write(
        keys.join("known.pub"),
        "untrusted comment: a stand-in\n\
         RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3\n",
    )
    .expect("a key");

    let open = fixture.cli(&["keys"]);
    assert!(
        open.all().contains("known"),
        "the key was not read when it could be, so nothing below is about a \
         store nobody can read:\n{}",
        open.all()
    );

    shut(&keys);
    let run = fixture.cli(&["keys"]);
    let out = run.all();
    open_again(&keys, 0o700);

    assert!(
        !out.contains("No publisher signing keys are known"),
        "a key store nobody can read is reported as a machine that trusts \
         nobody, which is the reassuring reading of a broken trust store:\n{out}"
    );
    assert!(
        out.contains("cannot be read"),
        "the operator is not told the store could not be read:\n{out}"
    );
    assert_ne!(run.code(), 0, "{out}");
}

#[test]
fn sessions_nobody_can_list_are_not_no_sessions() {
    let fixture = Fixture::new("shutsessions");
    fixture.write_config("");
    let sessions = fixture.home().join("sessions");
    std::fs::create_dir_all(sessions.join("s_one")).expect("a session directory");

    shut(&sessions);
    let run = fixture.cli(&["sessions", "--all"]);
    let out = run.all();
    open_again(&sessions, 0o700);

    assert!(
        !out.contains("No sessions."),
        "a session directory nobody can list is reported as a machine with no \
         sessions on it:\n{out}"
    );
    assert!(
        out.contains("cannot be read"),
        "the operator is not told the sessions could not be listed:\n{out}"
    );
    assert_ne!(
        run.code(),
        0,
        "a listing that could not be made exits as though it was made:\n{out}"
    );
}

#[test]
fn control_a_store_that_can_be_read_and_holds_nothing_says_so() {
    let fixture = Fixture::new("emptystores");
    fixture.write_config("");
    std::fs::create_dir_all(fixture.home().join("sessions")).expect("a session directory");
    std::fs::create_dir_all(fixture.home().join("keys")).expect("a key directory");

    let sessions = fixture.cli(&["sessions", "--all"]);
    assert_eq!(sessions.code(), 0, "{}", sessions.all());
    assert!(
        sessions.all().contains("No sessions."),
        "an empty session directory is reported as one that could not be read, \
         so the gate above would fire for any store at all:\n{}",
        sessions.all()
    );

    let keys = fixture.cli(&["keys"]);
    assert!(
        keys.all().contains("No publisher signing keys are known"),
        "an empty key store is reported as one that could not be read:\n{}",
        keys.all()
    );
    assert_eq!(keys.code(), 0, "{}", keys.all());
}

struct Shut {
    fixture: Fixture,
    path: std::path::PathBuf,
}

impl Shut {
    fn holding(tag: &str, under: &str) -> Shut {
        let fixture = Fixture::new(tag);
        fixture.write_config("");
        let path = fixture.home().join(under);
        std::fs::create_dir_all(path.join("one")).expect("a store with something in it");
        shut(&path);
        Shut { fixture, path }
    }
}

impl Drop for Shut {
    fn drop(&mut self) {
        open_again(&self.path, 0o700);
    }
}

#[test]
fn every_reading_command_over_a_store_it_cannot_read_says_so_and_exits_non_zero() {
    for (tag, under, command) in [
        ("shutusage", "sessions", vec!["usage"]),
        ("shutusageall", "sessions", vec!["usage", "--all"]),
        ("shutgrants", "sessions", vec!["grants", "list"]),
        ("shutcanary", "tools/canary", vec!["canary", "list"]),
        ("shutmodels", "models", vec!["models", "list"]),
    ] {
        let held = Shut::holding(tag, under);
        let run = held.fixture.cli(&command);
        let out = run.all();
        assert!(
            out.contains("cannot be read"),
            "`resolute {}` over a {under} store nobody can read does not say it \
             could not look:\n{out}",
            command.join(" ")
        );
        assert_ne!(
            run.code(),
            0,
            "`resolute {}` could not read its store and exits as though it \
             read it:\n{out}",
            command.join(" ")
        );
    }
}

#[test]
fn control_every_one_of_them_over_a_store_that_is_simply_empty_exits_zero() {
    for (tag, under, command) in [
        ("emptyusage", "sessions", vec!["usage"]),
        ("emptyusageall", "sessions", vec!["usage", "--all"]),
        ("emptygrants", "sessions", vec!["grants", "list"]),
        ("emptycanary", "tools/canary", vec!["canary", "list"]),
        ("emptymodels", "models", vec!["models", "list"]),
    ] {
        let fixture = Fixture::new(tag);
        fixture.write_config("");
        std::fs::create_dir_all(fixture.home().join(under)).expect("an empty store");
        let run = fixture.cli(&command);
        let out = run.all();
        assert!(
            !out.contains("cannot be read"),
            "`resolute {}` over an empty store says it could not read it, so the \
             gate above would fire for any store at all:\n{out}",
            command.join(" ")
        );
        assert_eq!(run.code(), 0, "`resolute {}`:\n{out}", command.join(" "));
    }
}

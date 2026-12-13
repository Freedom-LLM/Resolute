#[path = "common/terminal.rs"]
mod terminal;

use std::process::{Command, Stdio};

#[test]
fn a_session_takes_the_folder_now_at_its_path_only_from_the_operators_own_terminal() {
    let root = resolute::storage::scratch::root().join(format!("this-folder-gate-{}", resolute::session::live::new_id()));
    let home = root.join("home");
    std::fs::create_dir_all(root.join("project")).unwrap();
    let project = std::fs::canonicalize(root.join("project")).unwrap();
    let layout = resolute::storage::Layout::at(&home);
    let started = resolute::session::live::LiveSession::start(&layout, resolute::storage::perms::Policy::default(), 4096, project.to_str().unwrap(), "test/model", serde_json::Map::new(), None, None, None, None).unwrap();
    let id = started.id().to_string();
    drop(started);
    std::fs::rename(&project, root.join("project.old")).unwrap();
    std::fs::create_dir(&project).unwrap();
    let log = || std::fs::read(layout.session_events(&id)).unwrap();
    let before = log();
    let run = |tty: bool, owner: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_resolute"));
        command
            .args(["session", "resume", &id, "--this-folder"])
            .env("RESOLUTE_HOME", &home)
            .env_remove(resolute::sandbox::kill::PROCESS_OWNER);
        if owner {
            command.env(resolute::sandbox::kill::PROCESS_OWNER, "fixture-owner");
        }
        let keep = if tty {
            let (leader, follower) = terminal::a_terminal();
            command.stdin(Stdio::from(follower));
            Some(leader)
        } else {
            command.stdin(Stdio::null());
            None
        };
        let output = command.output().unwrap();
        drop(keep);
        output
    };
    let mut refusals = Vec::new();
    for (tty, owner, expected) in [(false, false, "stdin is not a terminal"), (true, true, "tool tree")] {
        let refused = run(tty, owner);
        refusals.push((refused.status.success(), String::from_utf8_lossy(&refused.stderr).into_owned(), expected, log() == before));
    }
    let accepted = run(true, false);
    let accepted_said = String::from_utf8_lossy(&accepted.stdout).into_owned();
    let resumed = resolute::session::live::LiveSession::resume(&layout, resolute::storage::perms::Policy::default(), 4096, &id).map(|_| ());
    let _ = std::fs::remove_dir_all(&root);
    for (succeeded, said, expected, unchanged) in refusals {
        assert!(!succeeded && said.contains(expected), "`resolute session resume --this-folder` ran where it should say `{expected}`: {said}");
        assert!(unchanged, "a refused `--this-folder` changed the session's log: {said}");
    }
    assert!(accepted.status.success() && accepted_said.contains("now holds the folder"), "the control failed: the operator's own terminal could not accept the folder: {accepted_said} {}", String::from_utf8_lossy(&accepted.stderr));
    assert!(resumed.is_ok(), "the operator accepted the folder from their terminal and the session still does not resume: {resumed:?}");
}

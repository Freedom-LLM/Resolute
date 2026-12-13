mod common;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use resolute::session::live::LiveSession;
use resolute::session::state::State;
use resolute::storage::Layout;
use resolute::storage::perms::Policy;

fn scratch() -> PathBuf {
    let root = resolute::storage::scratch::root().join(format!(
        "resolute-rejected-resume-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("project")).unwrap();
    root
}

fn released_session(root: &Path) -> String {
    let mut session = LiveSession::start(
        &Layout::at(root.join("home")),
        Policy::default(),
        4096,
        root.join("project").to_str().unwrap(),
        "probe-model",
        serde_json::Map::new(),
        None,
        None,
        None,
        None,
    )
    .unwrap();
    session
        .transition(State::Running, resolute::session::state::Reason::OperatorInitiated)
        .unwrap();
    session.id().to_string()
}

fn replace_start_pid(layout: &Layout, id: &str, pid: u32) {
    let path = layout.session_events(id);
    let body = std::fs::read_to_string(&path).unwrap();
    let mut lines = Vec::new();
    for line in body.lines() {
        let mut event: serde_json::Value = serde_json::from_str(line).unwrap();
        if event["type"] == "session_start" {
            event["payload"]["pid"] = pid.into();
        }
        lines.push(event.to_string());
    }
    let mut file = std::fs::File::create(&path).unwrap();
    writeln!(file, "{}", lines.join("\n")).unwrap();
    drop(file);
    let reviewed = resolute::events::chain::imported_fingerprint(&path).unwrap();
    assert!(resolute::events::chain::accept_imported(&path, &reviewed, Policy::default()).unwrap().holds());
}

fn a_held_program(mut command: Command) -> common::processes::Owned {
    command.args(["-c", "printf 'ready\\n'; IFS= read -r line"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit());
    let copied_at = std::time::Instant::now();
    let child = loop {
        match command.spawn() {
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && copied_at.elapsed() < std::time::Duration::from_secs(10) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            spawned => break spawned.unwrap(),
        }
    };
    let mut child = common::processes::Owned::adopt(child);
    let mut ready = [0; 6];
    child.take_stdout().unwrap().read_exact(&mut ready).unwrap();
    assert_eq!(&ready, b"ready\n", "the stand-in did not report readiness");
    assert!(child.try_wait().unwrap().is_none(), "the stand-in exited after reporting readiness");
    child
}

fn a_program_named(folder: &Path, name: &str, disguised: bool) -> common::processes::Owned {
    std::fs::create_dir_all(folder).unwrap();
    let program = folder.join(name);
    let shell = ["/usr/bin/bash", "/bin/bash"]
        .iter()
        .find_map(|path| std::fs::canonicalize(path).ok())
        .expect("this host has no shell to stand in for a writer");
    std::fs::copy(&shell, &program).unwrap();
    std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut command = Command::new(&program);
    if disguised {
        std::os::unix::process::CommandExt::arg0(&mut command, "bash");
    }
    let child = a_held_program(command);
    assert_eq!(std::fs::read_link(format!("/proc/{}/exe", child.pid())).unwrap(), program, "the stand-in's executable is not the copied program");
    child
}

#[test]
fn a_process_whose_command_line_only_mentions_resolute_is_not_taken_for_the_writer() {
    let root = scratch();
    let layout = Layout::at(root.join("home"));

    let id = released_session(&root);
    let mut command = Command::new("bash");
    std::os::unix::process::CommandExt::arg0(&mut command, "resolute-writer");
    let mut renamed = a_held_program(command);
    assert!(common::reads::a_process_file(std::path::Path::new(&format!("/proc/{}/cmdline", renamed.pid()))).is_some_and(|argv| argv.starts_with(b"resolute-writer")), "the stand-in did not take its command-line name");
    replace_start_pid(&layout, &id, renamed.pid());
    let by_its_name = LiveSession::resume(&layout, Policy::default(), 4096, &id).err();
    renamed.kill().unwrap();
    renamed.wait().unwrap();

    let id = released_session(&root);
    let mut from_the_folder = a_program_named(&root.join("resolute-target"), "sleep", false);
    replace_start_pid(&layout, &id, from_the_folder.pid());
    let by_its_folder = LiveSession::resume(&layout, Policy::default(), 4096, &id).err();
    from_the_folder.kill().unwrap();
    from_the_folder.wait().unwrap();

    let id = released_session(&root);
    let mut writer = a_program_named(&root.join("installed"), "resolute", true);
    replace_start_pid(&layout, &id, writer.pid());
    let held = LiveSession::resume(&layout, Policy::default(), 4096, &id).err();
    writer.kill().unwrap();
    writer.wait().unwrap();
    let _ = std::fs::remove_dir_all(&root);

    assert!(
        by_its_name.is_none(),
        "a program that only calls itself resolute on its command line was taken for the session's writer: {by_its_name:?}"
    );
    assert!(
        by_its_folder.is_none(),
        "a program run from a folder whose name holds the word resolute was taken for the session's writer: {by_its_folder:?}"
    );
    assert!(
        held.as_deref().is_some_and(|said| said.contains("still running")),
        "the control failed: a running resolute program that holds the session was not taken for its writer: {held:?}"
    );
}

#[test]
fn a_resume_refused_for_a_live_process_can_succeed_after_that_process_stops() {
    let root = scratch();
    let layout = Layout::at(root.join("home"));
    let id = released_session(&root);
    let mut holder = a_program_named(&root.join("writer"), "resolute-writer", true);
    replace_start_pid(&layout, &id, holder.pid());

    let refused = LiveSession::resume(&layout, Policy::default(), 4096, &id)
        .err()
        .expect("the live holder must refuse a second writer");
    assert!(refused.contains("still running"), "{refused}");

    holder.kill().unwrap();
    holder.wait().unwrap();
    let resumed = LiveSession::resume(&layout, Policy::default(), 4096, &id);
    assert!(
        resumed.is_ok(),
        "the rejected attempt kept the writer claim after its reason ended: {:?}",
        resumed.err()
    );
}

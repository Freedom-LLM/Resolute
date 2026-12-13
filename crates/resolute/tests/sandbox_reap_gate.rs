mod common;

use std::os::unix::process::CommandExt;
use std::time::{Duration, Instant};

#[test]
fn a_stop_reaches_a_detached_child_born_during_the_grace() {
    let root = resolute::storage::scratch::root().join(format!("reap-during-grace-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let ready = root.join("ready");
    let orphan = root.join("orphan");
    let script = format!(
        "spawn_child() {{ trap '' TERM; setsid sh -c 'echo $$ > {}; exec sleep 120' & }}; trap spawn_child TERM; echo ready > {}; while :; do sleep 0.02; done",
        orphan.display(), ready.display()
    );
    let mut child = common::processes::Owned::adopt(std::process::Command::new("/bin/sh")
        .args(["-c", &script]).process_group(0).spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready.exists() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(5)); }
    assert!(ready.exists(), "the root never became ready");
    let session = format!("reap-during-grace-{}", std::process::id());
    resolute::sandbox::kill::own_processes_as(&session);
    resolute::sandbox::kill::register_child(child.pid());
    let started = Instant::now();
    resolute::sandbox::kill::terminate_tree(&session, Duration::from_millis(500));
    let pid = common::reads::absent_or_read(&orphan).trim().parse::<i32>().ok();
    let survived = pid.is_some_and(|pid| !common::processes::wait_for_exit(pid, Duration::from_secs(1)));
    if let Some(pid) = pid {
        let _ = std::process::Command::new("kill").args(["-KILL", &pid.to_string()]).status();
    }
    let _ = child.kill();
    let _ = child.wait();
    std::fs::remove_dir_all(root).unwrap();
    eprintln!("child_born_during_grace={} survived={} elapsed={:?}", pid.is_some(), survived, started.elapsed());
    assert!(pid.is_some(), "the control never created a child during termination");
    assert!(!survived, "a detached child created after the first descendant scan survived the completed stop");
}

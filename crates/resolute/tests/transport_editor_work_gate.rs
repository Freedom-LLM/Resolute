use resolute::sandbox::catastrophic::detect;
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn empty_editor_bindings_finish_within_the_work_bound() {
    if std::env::var_os("RESOLUTE_EDITOR_BINDING_CHILD").is_some() {
        let assignments: String = (0..20_000).map(|index| format!("A{index}= ")).collect();
        let options = "-p ".repeat(20_000);
        let command = format!("{assignments}PAGER= git {options}status");
        let started = Instant::now();
        let found = detect(&command);
        eprintln!("EDITOR_WORK bindings=20000 options=20000 bytes={} elapsed={:?} found={found:?}", command.len(), started.elapsed());
        return;
    }
    for command in ["PAGER= git -p status", "A0= PAGER= git -p -p status"] {
        let found = detect(command);
        eprintln!("EDITOR_WORK_CONTROL command={command:?} found={found:?}");
        assert!(found.is_none(), "harmless editor binding changed: {command}");
    }
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "empty_editor_bindings_finish_within_the_work_bound", "--nocapture"])
        .env("RESOLUTE_EDITOR_BINDING_CHILD", "1").spawn().unwrap();
    let pid = child.id();
    let started = Instant::now();
    let (status, timeout) = loop {
        if let Some(status) = child.try_wait().unwrap() { break (status, false); }
        if started.elapsed() >= Duration::from_secs(5) {
            let _ = child.kill();
            break (child.wait().unwrap(), true);
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    eprintln!("EDITOR_WORK_CHILD pid={pid} elapsed={:?} status={status:?} timeout={timeout} reaped={}", started.elapsed(), child.try_wait().unwrap().is_some());
    assert!(!timeout && status.success(), "editor binding analysis exceeded five seconds");
}

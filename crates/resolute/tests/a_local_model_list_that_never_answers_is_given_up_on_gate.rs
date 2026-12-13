mod common;

use common::Fixture;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;

#[test]
fn an_ollama_that_never_answers_its_list_is_given_up_on_and_said() {
    let fixture = Fixture::new("ollama-silent");
    let bin = fixture.home().join("fake-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("ollama");
    std::fs::write(&fake, "#!/bin/sh\necho $$ > \"$0.pid\"\nexec sleep 600\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let inherited = std::env::var("PATH").unwrap_or_default();
    let mut child = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["setup", "model", common::ANSWERS_ON_STDIN])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .env("PATH", format!("{}:{inherited}", bin.display()))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the binary runs"),
    );
    child.take_stdin().expect("its input").write_all(b"2\n1\n").expect("the answers are written");
    let began = std::time::Instant::now();
    let mut finished = None;
    while began.elapsed() < std::time::Duration::from_secs(40) {
        if let Some(status) = child.try_wait().expect("the setup process can be asked") {
            finished = Some(status);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let asked = common::reads::absent_or_read(&bin.join("ollama.pid"));
    if let Ok(pid) = asked.trim().parse::<i32>() {
        // SAFETY: kill sends a signal to the fake's own process id, read from the file it wrote; nothing is dereferenced.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    let waited = began.elapsed();
    let said = match finished {
        Some(_) => child.output().map(|out| format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))).unwrap_or_default(),
        None => String::new(),
    };
    assert!(!asked.trim().is_empty(), "the control failed: setup never asked the fake ollama for its list");
    assert!(finished.is_some(), "setup waited on an `ollama list` that never answers for {} s with no end", waited.as_secs());
    assert!(said.contains("Ollama did not answer `ollama list`"), "setup gave up on the list without saying so: {said}");
}

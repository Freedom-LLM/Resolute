mod common;

use common::processes::Owned;
use common::{BIN, Fixture};
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Stdio};
use std::time::Duration;

const BOUND: Duration = Duration::from_secs(20);

#[test]
fn an_argument_that_is_not_text_is_refused_rather_than_a_panic() {
    let fixture = Fixture::new("hostile-args");

    let bad = std::ffi::OsStr::from_bytes(b"x\xff\xfey");
    let out = Command::new(BIN)
        .arg("agent")
        .arg("status")
        .arg(bad)
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .expect("the binary did not run");
    let said = String::from_utf8_lossy(&out.stderr).into_owned();

    assert!(
        !said.contains("panicked"),
        "a non-text argument panicked the product: {said}"
    );
    assert_ne!(
        out.status.code(),
        Some(101),
        "the product exited with a panic's code: {said}"
    );
    assert!(
        said.contains("not text") || said.contains("UTF-8"),
        "the refusal does not say what was wrong with the argument: {said}"
    );
    assert!(
        !said.contains("/rustc/"),
        "the message carries a compiler source path: {said}"
    );
}

#[test]
fn an_ordinary_argument_still_reaches_its_command() {
    let fixture = Fixture::new("hostile-args-control");
    let run = fixture.cli(&["agent", "status", "no-such-agent"]);
    let said = format!("{}{}", run.stdout, run.stderr);
    assert!(
        said.contains("no-such-agent"),
        "an ordinary argument stopped reaching its command: {said}"
    );
    assert!(
        !said.contains("not text"),
        "an ordinary argument was refused as non-text: {said}"
    );
}

const READS_A_PATH_WHOLE: &[(&str, &[&str])] = &[
    ("validate-schema", &["validate-schema"]),
    ("keys add", &["keys", "add", "a-key"]),
    ("import", &["import"]),
];

fn endless_paths(fixture: &Fixture) -> Vec<String> {
    let fifo = fixture.root.join("a-fifo");
    let path = std::ffi::CString::new(fifo.to_string_lossy().as_bytes())
        .expect("a path with no interior nul");
    // SAFETY: a valid C string and a literal mode; the call only creates a
    // filesystem node and reports failure through its return value.
    let made = unsafe { libc::mkfifo(path.as_ptr(), 0o600) };
    let mut out = vec!["/dev/zero".to_string(), "/dev/urandom".to_string()];
    if made == 0 {
        out.push(fifo.to_string_lossy().into_owned());
    }
    out
}

#[test]
fn no_command_reads_an_endless_path_for_ever() {
    let fixture = Fixture::new("hostile-path");
    let endless = endless_paths(&fixture);
    assert!(
        endless.len() >= 3,
        "the FIFO was not created, so one of the three shapes went untested"
    );

    for (label, argv) in READS_A_PATH_WHOLE {
        for path in &endless {
            let mut args: Vec<&str> = argv.to_vec();
            args.push(path);
            let mut child = Owned::adopt(
                Command::new(BIN)
                    .args(&args)
                    .current_dir(fixture.project())
                    .env("RESOLUTE_HOME", fixture.home())
                    .env("NO_COLOR", "1")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .expect("the binary did not run"),
            );

            let deadline = std::time::Instant::now() + BOUND;
            let finished = loop {
                match child.try_wait() {
                    Ok(Some(_)) => break true,
                    Ok(None) if std::time::Instant::now() >= deadline => break false,
                    Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                    Err(err) => panic!("could not wait for the binary: {err}"),
                }
            };
            if !finished {
                let _ = child.kill();
                let _ = child.wait();
                panic!("`resolute {label} {path}` was still reading after {BOUND:?}");
            }
            let out = child.output().expect("the binary did not finish");
            let said = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                said.contains("not a regular file"),
                "`resolute {label} {path}` finished but did not say why: {said}"
            );
        }
    }
}

#[test]
fn a_regular_file_still_reaches_the_commands_that_read_one() {
    let fixture = Fixture::new("hostile-path-regular");

    let key = fixture.root.join("publisher.pub");
    std::fs::write(
        &key,
        "untrusted comment: minisign public key\nRWTestKeyMaterial\n",
    )
    .expect("the key file");
    let added = fixture.cli(&["keys", "add", "a-key", key.to_str().expect("a utf-8 path")]);
    let said = format!("{}{}", added.stdout, added.stderr);
    assert!(
        !said.contains("not a regular file"),
        "a real file was refused as though it were a device: {said}"
    );

    let archive = fixture.root.join("backup.tar.gz");
    let exported = fixture.cli(&["export", archive.to_str().expect("a utf-8 path")]);
    assert!(
        exported.ok && archive.is_file(),
        "the export did not produce an archive, so import cannot be tested: {}{}",
        exported.stdout,
        exported.stderr
    );
    let into = fixture.root.join("restored");
    std::fs::create_dir_all(&into).expect("the destination");
    let imported = fixture.cli(&[
        "import",
        archive.to_str().expect("a utf-8 path"),
        "--into",
        into.to_str().expect("a utf-8 path"),
    ]);
    let said = format!("{}{}", imported.stdout, imported.stderr);
    assert!(
        !said.contains("not a regular file"),
        "the product refused an archive it had just written: {said}"
    );
}

#[test]
fn a_real_event_log_still_validates() {
    let fixture = Fixture::new("hostile-path-control");
    fixture.write_config("[daemon]\nshutdown_grace_secs = 1\n");
    let _daemon = Owned::adopt(
        Command::new(BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    );
    let socket = fixture.home().join("resolute.sock");
    let deadline = std::time::Instant::now() + Duration::from_secs(45);
    while std::time::Instant::now() < deadline && !socket.exists() {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(socket.exists(), "the daemon never bound its socket");

    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .expect("run --detach named no session");
    let log = fixture
        .home()
        .join("sessions")
        .join(session)
        .join("events.jsonl");
    assert!(
        log.is_file(),
        "the session wrote no log at {}",
        log.display()
    );

    let checked = fixture.cli(&["validate-schema", log.to_str().expect("a utf-8 path")]);
    assert!(
        checked.ok,
        "a real event log stopped validating: {}{}",
        checked.stdout, checked.stderr
    );
    assert!(
        checked.stdout.contains("All valid"),
        "the validator no longer says a good log is good: {}",
        checked.stdout
    );
}

mod common;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}};
use std::time::{Duration, Instant};
use common::Fixture;

fn command(fixture: &Fixture, args: &[&str]) -> std::process::Output {
    let output = Command::new("timeout")
        .args(["--kill-after=1", "8", env!("CARGO_BIN_EXE_resolute")])
        .args(args)
        .env("RESOLUTE_HOME", fixture.home())
        .env("RESOLUTE_CONFIG", fixture.home().join("config.toml"))
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .env_remove("RESOLUTE_MISSING_REFERENCE_TEST")
        .env("RESOLUTE_VALID_REFERENCE_TEST", "synthetic-valid-credential")
        .current_dir(fixture.project())
        .stdin(Stdio::null()).output().expect("run bounded configuration probe");
    assert_ne!(output.status.code(), Some(124), "configuration probe timed out");
    println!("COMMAND {args:?}\nEXIT {:?}\n{}{}", output.status.code(), String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    output
}

#[test]
fn unresolved_credentials_are_refused_before_any_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind credential wire probe");
    listener.set_nonblocking(true).expect("bounded accept loop");
    let address = listener.local_addr().expect("wire probe address");
    let count = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let seen = count.clone();
    let done = stop.clone();
    let worker = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done.load(Ordering::SeqCst) && Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    seen.fetch_add(1, Ordering::SeqCst);
                    stream.set_read_timeout(Some(Duration::from_secs(1))).expect("bound read");
                    let mut request = [0; 8192];
                    let size = stream.read(&mut request).expect("read wire request");
                    println!("UNEXPECTED WIRE {}", String::from_utf8_lossy(&request[..size]));
                    stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").expect("finish rejected request promptly");
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(2)),
                Err(error) => panic!("wire probe failed: {error}"),
            }
        }
    });
    let mut failures = Vec::new();
    for (name, reference, secrets) in [
        ("missing-secret", "secrets:provider.api_key", ""),
        ("missing-env", "${RESOLUTE_MISSING_REFERENCE_TEST}", ""),
        ("unclosed-env", "${RESOLUTE_MISSING_REFERENCE_TEST", ""),
        ("empty-secret", "secrets:provider.api_key", "[provider]\napi_key = \"\"\n"),
        ("wrong-type", "secrets:provider.api_key", "[provider]\napi_key = 5\n"),
        ("nested-secret", "secrets:provider.api_key", "[provider]\napi_key = \"secrets:other.key\"\n"),
    ] {
        let fixture = Fixture::new(name);
        fixture.write_config(&format!("model_max_retries = 0\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://{address}/v1\"\napi_key = \"{reference}\"\n"));
        std::fs::write(fixture.home().join("secrets.toml"), secrets).expect("write secret fixture");
        std::fs::set_permissions(fixture.home().join("secrets.toml"), std::fs::Permissions::from_mode(0o600)).expect("protect test secrets");
        for args in [vec!["config", "check"], vec!["run", "--no-setup", "--max-turns", "1", "Reply briefly"]] {
            let output = command(&fixture, &args);
            let text = String::from_utf8_lossy(&output.stderr).into_owned() + &String::from_utf8_lossy(&output.stdout);
            if output.status.success() || !text.contains("model.api_key") || !text.contains("config.toml") || !text.contains("config check") {
                failures.push(format!("{name}: missing actionable refusal for {args:?}: {text}"));
            }
        }
    }
    stop.store(true, Ordering::SeqCst);
    worker.join().expect("wire probe stopped");
    println!("WIRE connections={}", count.load(Ordering::SeqCst));
    assert_eq!(count.load(Ordering::SeqCst), 0, "an unresolved credential left the machine");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn resolved_credentials_and_optional_default_files_still_load() {
    for reference in ["synthetic-valid-credential", "${RESOLUTE_VALID_REFERENCE_TEST}", "secrets:provider.api_key"] {
        let fixture = Fixture::new("resolved-reference");
        fixture.write_config(&format!("[model]\napi_key = \"{reference}\"\n"));
        if reference.starts_with("secrets:") {
            std::fs::write(fixture.home().join("secrets.toml"), "[provider]\napi_key = \"${RESOLUTE_VALID_REFERENCE_TEST}\"\n").expect("write environment-backed secret");
            std::fs::set_permissions(fixture.home().join("secrets.toml"), std::fs::Permissions::from_mode(0o600)).expect("protect test secrets");
        }
        assert!(command(&fixture, &["config", "check"]).status.success(), "a resolved reference must load");
    }
}

#[test]
fn explicitly_named_missing_secrets_files_are_refused() {
    let fixture = Fixture::new("named-secrets-file");
    let missing = fixture.home().join("missing-secrets.toml");
    fixture.write_config(&format!("secrets_file = {:?}\n", missing.to_string_lossy()));
    let output = command(&fixture, &["config", "check"]);
    let text = String::from_utf8_lossy(&output.stderr).into_owned() + &String::from_utf8_lossy(&output.stdout);
    assert!(!output.status.success() && text.contains("secrets_file") && text.contains("missing-secrets.toml"), "{text}");
}

#[test]
fn references_nested_in_arrays_and_tables_are_checked() {
    use resolute::config::{diag::Diagnostics, load::parse_str, secrets, value::{Layer, Table}};
    let mut diagnostics = Diagnostics::new();
    let mut table = parse_str(Layer::User, std::path::Path::new("nested.toml"), "values = [[\"secrets:missing\"], { token = \"secrets:missing\" }]", &mut diagnostics).expect("parse nested references").table;
    secrets::resolve_secret_refs(&mut table, &Table::new(), &mut diagnostics);
    assert_eq!(diagnostics.fatals().count(), 2, "each nested reference must refuse");
    for diagnostic in diagnostics.items() { println!("{diagnostic}"); }
}

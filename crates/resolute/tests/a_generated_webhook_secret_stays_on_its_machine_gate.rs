mod common;

use common::{Fixture, FakeProvider};
use resolute::storage::{Layout, perms::Policy};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};

const OLD_SECRET: &str = "abababababababababababababababababababababababababababababababab";
const PASSWORD: &str = "snapshot fixture password";

fn seed(fixture: &Fixture) -> Layout {
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n");
    let layout = Layout::at(fixture.home());
    let secret = resolute::daemon::webhook::secret_path(&layout);
    std::fs::create_dir_all(secret.parent().unwrap()).unwrap();
    std::fs::write(secret, OLD_SECRET).unwrap();
    std::fs::write(layout.root().join("platforms").join("record"), "platform record").unwrap();
    std::fs::create_dir_all(layout.root().join("notes")).unwrap();
    std::fs::write(layout.root().join("notes/telegram-webhook-secret"), "ordinary note").unwrap();
    layout
}

fn snapshot(fixture: &Fixture) -> (PathBuf, String) {
    use resolute::backup::*;
    resolute::daemon::credentials::set_the_password(&fixture.home(), PASSWORD).unwrap();
    let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 2, folder: fixture.root.join("copies"), max_size: None };
    initialize_backup_folder(&fixture.home(), &plan.folder, PASSWORD, "this machine").unwrap();
    let name = create_backup_snapshot(&fixture.home(), &plan, 1, u64::MAX).unwrap().snapshot.unwrap();
    (plan.folder, name)
}

fn exported_without_the_webhook_secret(with_secrets: bool) {
    let fixture = Fixture::new(&format!("webhook-secret-export-{with_secrets}"));
    let layout = seed(&fixture);
    let secret = resolute::daemon::webhook::secret_path(&layout);
    let relative = secret.strip_prefix(layout.root()).unwrap();
        let archive = fixture.root.join(format!("export-{with_secrets}.tar.gz"));
        let mut args = vec!["export", archive.to_str().unwrap()];
        if with_secrets { args.push("--with-secrets"); }
        let outcome = fixture.cli(&args);
        assert!(outcome.ok, "{}", outcome.all());
        let entries = resolute::storage::archive::read(std::fs::File::open(archive).unwrap()).unwrap();
        assert!(!entries.iter().any(|entry| entry.path == relative), "the export carries the machine's webhook credential: {}", outcome.all());
        assert!(!entries.iter().any(|entry| entry.data.windows(OLD_SECRET.len()).any(|bytes| bytes == OLD_SECRET.as_bytes())));
        assert!(entries.iter().any(|entry| entry.path == Path::new("platforms/record") && entry.data == b"platform record"));
        assert!(entries.iter().any(|entry| entry.path == Path::new("notes/telegram-webhook-secret") && entry.data == b"ordinary note"));
    assert_eq!(std::fs::read_to_string(secret).unwrap(), OLD_SECRET);
}

#[test]
fn an_export_leaves_the_generated_webhook_credential_on_its_machine() { exported_without_the_webhook_secret(false); }

#[test]
fn an_export_with_secrets_still_leaves_the_generated_webhook_credential_on_its_machine() { exported_without_the_webhook_secret(true); }

#[test]
fn an_encrypted_snapshot_leaves_the_generated_webhook_credential_out() {
    let fixture = Fixture::new("webhook-secret-snapshot");
    seed(&fixture);
    let (folder, name) = snapshot(&fixture);
    let restored = fixture.root.join("restored");
    common::restore_snapshot(&folder, &name, PASSWORD, &restored).unwrap();
    let layout = Layout::at(&restored);
    assert!(!resolute::daemon::webhook::secret_path(&layout).exists(), "the encrypted snapshot restored the old webhook credential");
    assert_eq!(std::fs::read(restored.join("platforms/record")).unwrap(), b"platform record");
    assert_eq!(std::fs::read(restored.join("notes/telegram-webhook-secret")).unwrap(), b"ordinary note");
}

struct Telegram {
    url: String,
    registered: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Telegram {
    fn start() -> Self {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        listener.set_nonblocking(true).unwrap();
        let registered = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let saved = registered.clone();
        let stopping = stop.clone();
        let thread = std::thread::spawn(move || {
            while !stopping.load(Ordering::SeqCst) {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => { std::thread::sleep(std::time::Duration::from_millis(5)); continue; }
                    Err(why) => panic!("fixture listener failed: {why}"),
                };
                stream.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
                let Some((request, _, body)) = common::read_http_message(&mut stream) else { continue; };
                let value: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
                let result = if request.contains("/getMe") {
                    serde_json::json!({"id":1,"username":"fixture_bot"})
                } else {
                    if request.contains("/setWebhook") { saved.lock().unwrap().push(value["secret_token"].as_str().unwrap().to_owned()); }
                    serde_json::json!(true)
                };
                let reply = serde_json::json!({"ok":true,"result":result}).to_string();
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).as_bytes());
            }
        });
        Self { url, registered, stop, thread: Some(thread) }
    }
}

impl Drop for Telegram {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.take().unwrap().join().unwrap();
    }
}

#[test]
fn a_restored_daemon_registers_a_fresh_webhook_credential_and_reuses_it_on_restart() {
    let fixture = Fixture::new("webhook-secret-restored-daemon");
    let layout = seed(&fixture);
    let directory = resolute::agents::identity::install_dir(&layout, "worker").unwrap();
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join(resolute::agents::identity::MANIFEST_FILE), "[agent]\nname = \"worker\"\nversion = \"1.0.0\"\nsummary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Check sources.\"\n[runtime]\nmodel = \"test/model\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n[platforms]\ntelegram = \"@fixture_bot\"\n").unwrap();
    resolute::agents::index::install(&layout, "worker", Policy::default()).unwrap();
    resolute::agents::index::activate(&layout, "worker", Policy::default()).unwrap();
    let (folder, name) = snapshot(&fixture);
    let restored = fixture.root.join("restored");
    common::restore_snapshot(&folder, &name, PASSWORD, &restored).unwrap();
    let telegram = Telegram::start();
    let model = FakeProvider::start(Vec::new());
    let mut port = common::ports::Held::take(1);
    let receiver_port = port.port();
    let config = format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n[platforms]\nallowed_user_ids = [\"42\"]\nallowed_chat_ids = [\"12345\"]\n[platforms.telegram]\ntoken = \"7654321:AAH0testtokentesttokentesttokentes\"\napi_base_url = \"{}\"\nmode = \"webhook\"\nwebhook_url = \"https://bots.example.invalid\"\nwebhook_port = {receiver_port}\n", model.base_url(), telegram.url);
    std::fs::write(restored.join("config.toml"), config).unwrap();
    port.release();
    let mut fresh = None;
    for round in 0..2 {
        let daemon = common::processes::Owned::adopt(std::process::Command::new(common::BIN).args(["daemon", "start"]).current_dir(fixture.project()).env("RESOLUTE_HOME", &restored).env("NO_COLOR", "1").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap());
        let began = std::time::Instant::now();
        loop {
            if telegram.registered.lock().unwrap().len() > round { break; }
            assert!(began.elapsed() < std::time::Duration::from_secs(30), "restored daemon did not register its webhook: {}", common::reads::absent_or_read(&restored.join("daemon.log")));
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let secret = std::fs::read_to_string(resolute::daemon::webhook::secret_path(&Layout::at(&restored))).unwrap();
        assert_ne!(secret.trim(), OLD_SECRET, "a restored daemon reused the source machine's credential");
        assert_eq!(secret.trim().len(), 64);
        assert!(secret.trim().bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(telegram.registered.lock().unwrap()[round], secret.trim());
        if let Some(first) = &fresh { assert_eq!(first, secret.trim(), "an ordinary restart rotated the fresh credential"); } else { fresh = Some(secret.trim().to_owned()); }
        let stopped = std::process::Command::new(common::BIN).args(["daemon", "stop"]).current_dir(fixture.project()).env("RESOLUTE_HOME", &restored).env("NO_COLOR", "1").output().unwrap();
        assert!(stopped.status.success());
        drop(daemon);
    }
    assert!(model.requests().is_empty(), "the fixture unexpectedly ran a model");
    assert_eq!(std::fs::read_to_string(resolute::daemon::webhook::secret_path(&layout)).unwrap(), OLD_SECRET);
}

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::fd::FromRawFd;
use std::os::unix::ffi::OsStrExt;
use std::sync::Arc;

use common::Fixture;
use resolute::daemon::{browser, dashboard};
use resolute::storage::{Layout, perms::Policy};
use serde_json::{Value, json};

struct Creations {
    watcher: std::fs::File,
}

impl Creations {
    fn in_folder(folder: &std::path::Path) -> Self {
        // SAFETY: the call takes only flags and returns a fresh descriptor.
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        assert!(fd >= 0);
        // SAFETY: ownership of the live descriptor is transferred exactly once.
        let watcher = unsafe { std::fs::File::from_raw_fd(fd) };
        let watched = std::ffi::CString::new(folder.as_os_str().as_bytes()).unwrap();
        // SAFETY: the descriptor and nul-terminated path remain live through the call.
        assert!(unsafe { libc::inotify_add_watch(fd, watched.as_ptr(), libc::IN_CREATE) } >= 0);
        Self { watcher }
    }

    fn seen(&mut self) -> Vec<String> {
        let mut names = Vec::new();
        let mut bytes = [0u8; 32768];
        while let Ok(n) = self.watcher.read(&mut bytes) {
            if n == 0 {
                break;
            }
            let mut offset = 0;
            while offset + 16 <= n {
                let len = u32::from_ne_bytes(bytes[offset + 12..offset + 16].try_into().unwrap()) as usize;
                let name = bytes[offset + 16..offset + 16 + len].split(|byte| *byte == 0).next().unwrap_or_default();
                names.push(String::from_utf8_lossy(name).into_owned());
                offset += 16 + len;
            }
        }
        names
    }
}

struct Door {
    fixture: Fixture,
    server: dashboard::Server,
    launch: String,
}

impl Door {
    fn open(tag: &str) -> Self {
        let fixture = Fixture::new(tag);
        resolute::daemon::credentials::set_the_password(&fixture.home(), "correct horse battery").unwrap();
        let layout = Layout::at(fixture.home());
        let registry = resolute::daemon::registry::Registry::new(fixture.home(), resolute::daemon::perm::Broker::new());
        let mcp = Arc::new(resolute::mcp::listen::Control::new(registry.clone(), layout.clone(), resolute::mcp::provider::Settings::default(), Policy::default()));
        let stores = Arc::new(resolute::storage::stores::Roots::under_home(&layout));
        stores.ensure().unwrap();
        let launch = browser::mint().unwrap();
        let access = Arc::new(browser::Access::new(launch.clone(), browser::UNREACHED_GRACE));
        let surface = Arc::new(browser::Surface { registry, mcp, stores, policy: Policy::default(), access });
        let log = Arc::new(resolute::daemon::log::DaemonLog::open(&layout.daemon_log(), false).unwrap());
        let server = dashboard::serve_where(&dashboard::Reachable::at("127.0.0.1", "resolute-box"), Some(0), log, Some(surface)).unwrap();
        Self { fixture, server, launch }
    }

    fn post(&self, path: &str, token: Option<&str>, body: Value) -> Value {
        let body = body.to_string();
        let mut wire = TcpStream::connect(("127.0.0.1", self.server.port)).unwrap();
        wire.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
        let carried = token.map(|token| format!("X-Resolute-Token: {token}\r\n")).unwrap_or_default();
        write!(
            wire,
            "POST {path} HTTP/1.1\r\nHost: resolute-box:1776\r\nOrigin: http://resolute-box:1776\r\n{carried}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut reply = String::new();
        let _ = wire.read_to_string(&mut reply);
        let answer = reply.split_once("\r\n\r\n").and_then(|(_, body)| serde_json::from_str(body).ok()).unwrap_or(Value::Null);
        if path == "/api/hello" { common::dashboard_password::unlock(&format!("127.0.0.1:{}",self.server.port), "resolute-box:1776", &answer); }
        answer
    }

    fn said(&self, token: &str, request: Value) -> Value {
        let answer = self.post("/api/call", Some(token), request);
        answer["messages"].as_array().and_then(|frames| frames.iter().find(|frame| frame["type"] == "reply" || frame["type"] == "error")).cloned().unwrap_or(answer)
    }

    fn the_machines_page(&self) -> String {
        let hello = self.post("/api/hello", None, json!({"launch": self.launch}));
        hello["token"].as_str().unwrap_or_else(|| panic!("the machine's page was not let in: {hello}")).to_string()
    }

    fn a_device_at_read(&self) -> String {
        let asked = self.post("/api/pair", None, json!({"label": "Tablet"}));
        let pairing = asked["pairing"].as_str().expect("no pairing was handed back").to_string();
        let code = asked["code"].as_str().expect("no code was shown").to_string();
        let approved = self.fixture.cli(&["devices", "approve", &code]);
        assert!(approved.ok, "the device was not paired at read:\n{}", approved.all());
        let after = self.post("/api/pair/wait", None, json!({"pairing": pairing}));
        let secret = after["device"].as_str().unwrap_or_else(|| panic!("the paired device got no secret: {after}")).to_string();
        let signed = self.post("/api/hello", None, json!({"device": secret}));
        signed["token"].as_str().unwrap_or_else(|| panic!("the paired device was not let in: {signed}")).to_string()
    }
}

#[test]
fn a_directory_check_of_a_folder_in_the_data_root_is_refused_before_anything_is_written_there() {
    let fixture = Fixture::new("check-data-root");
    let inside = fixture.home().join("a-folder-in-the-data-root");
    std::fs::create_dir_all(&inside).unwrap();
    let mut created = Creations::in_folder(&inside);
    let checked = resolute::daemon::workspace::check_for_session(&fixture.home(), &inside.display().to_string());
    let written = created.seen();
    assert!(checked.is_err(), "the control failed: a folder inside the data root passed the check");
    assert!(written.is_empty(), "the check wrote into a folder inside the data root before refusing it: {written:?}");
    let control = fixture.project();
    let mut created = Creations::in_folder(&control);
    let checked = resolute::daemon::workspace::check_for_session(&fixture.home(), &control.display().to_string());
    assert!(checked.as_ref().is_ok_and(|checked| checked.writable), "the control failed: the project folder was not found writable");
    assert!(created.seen().is_empty(), "the check wrote into the folder it found writable");
    std::fs::write(control.join("written-by-the-test"), "seen").unwrap();
    assert!(!created.seen().is_empty(), "the control failed: a file written into the watched folder was not seen, so this watch sees nothing");
}

#[test]
fn an_approved_device_can_check_its_project_directory() {
    let door = Door::open("check-at-read");
    let device = door.a_device_at_read();
    let folder = door.fixture.project();
    let mut created = Creations::in_folder(&folder);
    let answer = door.said(&device, json!({"type": "directory.check", "path": folder.display().to_string()}));
    let written = created.seen();
    assert!(written.is_empty(), "an approved browser's directory check wrote into its chosen project: {written:?}");
    assert_eq!(answer["data"]["writable"], true, "an approved browser lacks full access: {answer}");
    let page = door.the_machines_page();
    let control = door.said(&page, json!({"type": "directory.check", "path": folder.display().to_string()}));
    assert_eq!(control["data"]["writable"], true, "the control failed: the machine's own page could not check the folder: {control}");
    std::fs::write(folder.join("written-by-the-test"), "seen").unwrap();
    assert!(!created.seen().is_empty(), "the control failed: a file written into the watched folder was not seen, so this watch sees nothing");
}

#[test]
fn a_session_start_in_a_folder_of_the_data_root_is_refused_before_anything_is_written_there() {
    let door = Door::open("start-data-root");
    let inside = door.fixture.home().join("a-folder-in-the-data-root");
    std::fs::create_dir_all(&inside).unwrap();
    let page = door.the_machines_page();
    let mut created = Creations::in_folder(&inside);
    let answer = door.said(&page, json!({"type": "session.start", "project_path": inside.display().to_string(), "model": "test/model", "detach": true}));
    let written = created.seen();
    assert_eq!(answer["type"], "error", "the control failed: a session was started in a folder inside the data root: {answer}");
    assert!(written.is_empty(), "starting a session wrote into a folder inside the data root before refusing it: {written:?} ({answer})");
}


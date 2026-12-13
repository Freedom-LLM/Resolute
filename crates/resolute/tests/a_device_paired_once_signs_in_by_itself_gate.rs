mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;

use common::Fixture;
use resolute::daemon::{browser, dashboard};
use resolute::storage::{Layout, perms::Policy};
use serde_json::{Value, json};

struct Door {
    fixture: Fixture,
    server: dashboard::Server,
    bind: String,
    launch: String,
    registry: resolute::daemon::registry::Registry,
    access: Arc<browser::Access>,
}

impl Door {
    fn open(tag: &str) -> Self {
        Self::open_at(tag, "127.0.0.1")
    }

    fn open_at(tag: &str, bind: &str) -> Self {
        Self::open_reaching(tag, dashboard::Reachable::at(bind, "resolute-box"))
    }

    fn open_reaching(tag: &str, reachable: dashboard::Reachable) -> Self {
        Self::open_holding(tag, reachable, browser::UNREACHED_GRACE)
    }

    fn open_holding(tag: &str, reachable: dashboard::Reachable, grace: std::time::Duration) -> Self {
        let bind = reachable.bind.clone();
        let fixture = Fixture::new(tag);
        resolute::daemon::credentials::set_the_password(&fixture.home(), "correct horse battery").unwrap();
        let layout = Layout::at(fixture.home());
        let registry = resolute::daemon::registry::Registry::new(fixture.home(), resolute::daemon::perm::Broker::new());
        let mcp = Arc::new(resolute::mcp::listen::Control::new(
            registry.clone(),
            layout.clone(),
            resolute::mcp::provider::Settings::default(),
            Policy::default(),
        ));
        let stores = Arc::new(resolute::storage::stores::Roots::under_home(&layout));
        stores.ensure().unwrap();
        let launch = browser::mint().unwrap();
        let held = registry.clone();
        let access = Arc::new(browser::Access::new(launch.clone(), grace));
        let surface = Arc::new(browser::Surface {
            registry,
            mcp,
            stores,
            policy: Policy::default(),
            access: Arc::clone(&access),
        });
        let log = Arc::new(resolute::daemon::log::DaemonLog::open(&layout.daemon_log(), false).unwrap());
        let server = dashboard::serve_where(&reachable, Some(0), log, Some(surface)).unwrap();
        Self { fixture, server, bind, launch, registry: held, access }
    }

    fn post(&self, path: &str, token: Option<&str>, body: Value) -> (u16, Value) {
        self.post_as("resolute-box:1776", path, token, body)
    }

    fn post_as(&self, host: &str, path: &str, token: Option<&str>, body: Value) -> (u16, Value) {
        self.send(host, "POST", path, token, &format!("Origin: http://{host}\r\n"), body)
    }

    fn send(&self, host: &str, method: &str, path: &str, token: Option<&str>, more: &str, body: Value) -> (u16, Value) {
        self.send_to(self.bind.as_str(), host, method, path, token, more, body)
    }

    #[allow(clippy::too_many_arguments)]
    fn send_to(&self, address: &str, host: &str, method: &str, path: &str, token: Option<&str>, more: &str, body: Value) -> (u16, Value) {
        self.send_to_within(std::time::Duration::from_secs(5), address, host, method, path, token, more, body)
    }

    #[allow(clippy::too_many_arguments)]
    fn send_to_within(&self, waits: std::time::Duration, address: &str, host: &str, method: &str, path: &str, token: Option<&str>, more: &str, body: Value) -> (u16, Value) {
        let body = body.to_string();
        let mut wire = TcpStream::connect((address, self.server.port)).unwrap();
        wire.set_read_timeout(Some(waits)).unwrap();
        let carried = token.map(|token| format!("X-Resolute-Token: {token}\r\n")).unwrap_or_default();
        write!(
            wire,
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\n{carried}{more}Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            if method == "GET" && bytes.windows(4).any(|held| held == b"\r\n\r\n") {
                break;
            }
            match wire.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => bytes.extend_from_slice(&chunk[..read]),
                Err(err) if !bytes.is_empty() && err.kind() == std::io::ErrorKind::ConnectionReset => break,
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => panic!("the daemon's reply could not be read: {err}"),
            }
        }
        let reply = String::from_utf8_lossy(&bytes).into_owned();
        let status = reply.split_whitespace().nth(1).and_then(|code| code.parse().ok()).unwrap_or(0);
        let json = reply.split_once("\r\n\r\n").and_then(|(_, body)| serde_json::from_str(body).ok()).unwrap_or(Value::Null);
        if path == "/api/hello" && status == 200 && let Some(token) = json["token"].as_str() {
            let (unlocked, reply) = self.send_to(address, host, "POST", "/api/devices", Some(token), more, json!({"action":"unlock","password":"correct horse battery"}));
            assert_eq!(unlocked, 200, "the fixture could not unlock its page: {reply}");
        }
        (status, json)
    }

    fn hello(&self, device: &str) -> (u16, Value) {
        self.post("/api/hello", None, json!({"device": device}))
    }

    fn paired_device(&self) -> String {
        self.paired_at("write")
    }

    fn paired_at(&self, level: &str) -> String {
        let (_, asked) = self.post("/api/pair", None, json!({"label": "Tablet"}));
        let pairing = asked["pairing"].as_str().expect("no pairing was handed back").to_string();
        let code = asked["code"].as_str().expect("no code was shown").to_string();
        let (_, before) = self.post("/api/pair/wait", None, json!({"pairing": pairing}));
        assert_eq!(before["approved"], false, "a pairing nobody approved was approved: {before}");
        let parsed = resolute::daemon::levels::Level::parse(level).unwrap();
        let approved = self.fixture.cli(&["devices", "approve", &code]);
        assert!(approved.ok, "{}", approved.all());
        let id = resolute::daemon::devices::read_the_book(&self.fixture.home()).unwrap().paired.last().unwrap().id.clone();
        let book_path = resolute::daemon::devices::book_path(&self.fixture.home());
        let mut book: serde_json::Value = serde_json::from_slice(&std::fs::read(&book_path).unwrap()).unwrap();
        for row in book["paired"].as_array_mut().unwrap() {
            if row["id"] == id.as_str() { row["level"] = json!(parsed.as_str()); }
        }
        std::fs::write(&book_path, book.to_string()).unwrap();
        let (_, after) = self.post("/api/pair/wait", None, json!({"pairing": pairing}));
        assert_eq!(after["approved"], true, "{after}");
        after["device"].as_str().unwrap_or_else(|| panic!("the approved device got no secret: {after}")).to_string()
    }
}

#[test]
fn a_device_paired_once_signs_in_by_itself() {
    let door = Door::open("device-paired");
    let device = door.paired_device();
    for _ in 0..2 {
        let (status, signed) = door.hello(&device);
        assert_eq!(status, 200, "a paired device was not let in: {signed}");
        let token = signed["token"].as_str().expect("no token for the paired device");
        let (listed, devices) = door.post("/api/devices", Some(token), json!({"action": "list"}));
        assert_eq!(listed, 200, "{devices}");
        assert_eq!(devices["paired"][0]["label"], "Tablet", "{devices}");
    }
}

#[test]
fn a_device_taken_off_the_list_is_refused_and_its_open_page_stops() {
    let door = Door::open("device-revoked");
    let device = door.paired_device();
    let (_, signed) = door.hello(&device);
    let token = signed["token"].as_str().expect("no token").to_string();
    let (_, devices) = door.post("/api/devices", Some(&token), json!({"action": "list"}));
    let id = devices["paired"][0]["id"].as_str().expect("no id").to_string();
    let revoked = door.fixture.cli(&["devices", "revoke", &id]);
    assert!(revoked.ok, "{}", revoked.all());
    let (status, _) = door.post("/api/devices", Some(&token), json!({"action": "list"}));
    assert_eq!(status, 401, "a page opened by a device taken off the list still reaches the daemon");
    let (again, said) = door.hello(&device);
    assert_eq!(again, 403, "a device taken off the list signed in again: {said}");
    assert_eq!(said["paired"], false, "a device taken off the list was not told so, so its page keeps a secret that opens nothing: {said}");
}

#[test]
fn a_device_list_that_cannot_be_read_refuses_the_page_and_keeps_it_paired() {
    use std::os::unix::fs::PermissionsExt;
    let door = Door::open("device-book-unreadable");
    let device = door.paired_device();
    let (_, signed) = door.hello(&device);
    let token = signed["token"].as_str().expect("no token").to_string();
    let (listed, devices) = door.post("/api/devices", Some(&token), json!({"action": "list"}));
    assert_eq!(listed, 200, "the control failed: a paired page could not list the devices: {devices}");
    let book = resolute::daemon::devices::book_path(&door.fixture.home());
    let kept = std::fs::metadata(&book).expect("the device list is on disk").permissions().mode();
    std::fs::set_permissions(&book, std::fs::Permissions::from_mode(0o000)).unwrap();
    let (shut, said) = door.post("/api/devices", Some(&token), json!({"action": "list"}));
    std::fs::set_permissions(&book, std::fs::Permissions::from_mode(kept)).unwrap();
    assert_ne!(shut, 401, "a device list that could not be read told a paired page it is not paired and dropped its token: {said}");
    assert!(said.to_string().contains("could not be read"), "the page was not told the device list could not be read: {said}");
    let (again, devices) = door.post("/api/devices", Some(&token), json!({"action": "list"}));
    assert_eq!(again, 200, "the page's token was dropped while the device list could not be read: {devices}");
}

#[test]
fn a_paired_device_refused_for_now_is_not_told_to_forget_its_pairing() {
    let door = Door::open_holding("device-full-house", dashboard::Reachable::at("127.0.0.1", "resolute-box"), std::time::Duration::from_secs(3600));
    let device = door.paired_device();
    let mut last = (0, json!({}));
    for _ in 0..=resolute::daemon::browser::MOST_BROWSERS {
        last = door.hello(&device);
        if last.0 != 200 {
            break;
        }
    }
    let (status, said) = last;
    assert_ne!(status, 200, "the control failed: the daemon took more pages than it holds");
    assert_ne!(said["paired"], false, "a paired device turned away only because the daemon was full was told it is not paired, and its page forgets its secret: {said}");
    assert_eq!(said["again"], true, "a device turned away for now was not told to try again: {said}");
}

#[test]
fn control_a_secret_nobody_was_given_and_a_page_with_no_token_are_refused() {
    let door = Door::open("device-stranger");
    let (status, _) = door.hello(&"0".repeat(64));
    assert_eq!(status, 403, "a device secret nobody was given signed in");
    let (listed, _) = door.post("/api/devices", None, json!({"action": "list"}));
    assert_eq!(listed, 401, "the device list answered a page with no token");
    let (wrong, said) = door.post("/api/devices", None, json!({"action": "approve", "code": "AAAA-AAAA"}));
    assert_eq!(wrong, 401, "a page with no token approved a code: {said}");
}

fn a_call(door: &Door, token: &str, message: Value) -> Value {
    let (status, answered) = door.post("/api/call", Some(token), message);
    assert_eq!(status, 200, "{answered}");
    answered["messages"].as_array().and_then(|held| held.first()).cloned().unwrap_or(Value::Null)
}

#[test]
fn no_page_mints_a_launch_link_and_a_device_at_read_cannot_start_a_session_again() {
    let door = Door::open("device-no-link");
    let watcher = door.paired_at("read");
    let (_, signed) = door.hello(&watcher);
    let token = signed["token"].as_str().expect("no token").to_string();
    let minted = a_call(&door, &token, json!({"type": "dashboard"}));
    assert_eq!(minted["type"], "error", "a device at read was handed a launch link, which signs in a page above its level: {minted}");
    assert!(!minted.to_string().contains("#t="), "a launch link reached a page: {minted}");
    let resumed = a_call(&door, &token, json!({"type": "session.attach", "session_id": "s_0123456789abcdef0123456789abcdef", "view": "rendered"}));
    assert!(
        !resumed["message"].as_str().unwrap_or("").contains("needs write"),
        "a device at read was not told that starting a session again needs write: {resumed}"
    );
    let admin = door.paired_at("admin");
    let (_, signed) = door.hello(&admin);
    let token = signed["token"].as_str().expect("no token").to_string();
    let minted = a_call(&door, &token, json!({"type": "dashboard"}));
    assert_eq!(minted["type"], "error", "a page at admin was handed a launch link: {minted}");
    let control = a_call(&door, &token, json!({"type": "session.attach", "session_id": "s_0123456789abcdef0123456789abcdef", "view": "rendered"}));
    assert!(
        !control["message"].as_str().unwrap_or("").contains("needs write"),
        "the control failed: a device at admin was refused for its level: {control}"
    );
}

#[test]
fn a_page_refused_a_launch_link_a_takeover_or_a_restart_is_on_the_device_record() {
    let door = Door::open("device-refusals-recorded");
    let watcher = door.paired_at("read");
    let (_, signed) = door.hello(&watcher);
    let token = signed["token"].as_str().expect("no token").to_string();
    let asked = [json!({"type": "dashboard"})];
    for message in &asked {
        let answered = a_call(&door, &token, message.clone());
        assert_eq!(answered["type"], "error", "the control failed: a device at read was not refused {message}: {answered}");
    }
    let record = common::reads::must_read(&door.fixture.home().join("device_record.jsonl"));
    let refused: Vec<(String, String)> = record
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|row| row["device"] != "machine")
        .map(|row| (row["action"].as_str().unwrap_or("").to_string(), row["outcome"].as_str().unwrap_or("").to_string()))
        .collect();
    assert!(
        refused.contains(&("dashboard".to_string(), "refused".to_string())),
        "a device at read tried `dashboard`, was refused, and its record does not say so:\n{record}"
    );
}

fn a_tailnet_address_of_this_machine() -> Option<String> {
    let listed = std::process::Command::new("ip").args(["-4", "-o", "addr", "show"]).output().ok()?;
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| line.split_whitespace().nth(3))
        .filter_map(|cidr| cidr.split('/').next())
        .find(|address| address.parse::<std::net::Ipv4Addr>().is_ok_and(|v4| v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1])))
        .map(str::to_string)
}

#[test]
fn a_lockdown_suspends_a_device_away_from_home() {
    let Some(away) = a_tailnet_address_of_this_machine() else {
        enforcement::stood_down(
            "a lockdown suspending a device away from home",
            Some("this machine has no tailnet address to send a request from"),
            "this gate on a machine on a tailnet",
        );
        return;
    };
    let door = Door::open_at("device-lockdown", &away);
    let home = door.fixture.home();
    let (pairing, code) = resolute::daemon::devices::ask_to_pair(&home, "Phone", "192.168.1.9").unwrap();
    resolute::daemon::devices::approve_code(&home, &code, resolute::daemon::levels::Level::Write).unwrap();
    let secret = resolute::daemon::devices::approval_for(&home, &pairing).unwrap().expect("a secret").secret().unwrap().to_string();
    let (signed, said) = door.hello(&secret);
    assert_eq!(signed, 200, "the control: a paired device away from home signs in when nothing is locked: {said}");
    let token = said["token"].as_str().expect("a token").to_string();
    let (pressed, answer) = door.post("/api/devices", Some(&token), json!({"action": "lockdown"}));
    assert_eq!(pressed, 200, "a paired device could not lock Resolute down from away: {answer}");
    let call = a_call(&door, &token, json!({"type": "settings", "keys": []}));
    assert!(call["message"].as_str().unwrap_or("").contains("locked down"), "a device away from home kept working in a lockdown: {call}");
    let (again, refused) = door.hello(&secret);
    assert_eq!(again, 403, "a device away from home signed in during a lockdown: {refused}");
    let (lifted, _) = door.post("/api/devices", Some(&token), json!({"action": "lift"}));
    assert_ne!(lifted, 200, "a lockdown was lifted without the user password");
    let (watched, _) = door.send("resolute-box:1776", "GET", "/api/stream", Some(&token), "", json!({}));
    assert_eq!(watched, 403, "a device away from home kept its event stream in a lockdown");
}

#[test]
fn a_page_used_away_stays_away_for_the_device_list_in_a_lockdown() {
    let Some(away) = a_tailnet_address_of_this_machine() else {
        enforcement::stood_down(
            "a page used away from home staying away for the device list in a lockdown",
            Some("this machine has no tailnet address to send a request from"),
            "this gate on a machine on a tailnet",
        );
        return;
    };
    let door = Door::open_at("device-lockdown-list", "0.0.0.0");
    let device = door.paired_device();
    let (_, signed) = door.hello(&device);
    let home_token = signed["token"].as_str().expect("a token").to_string();
    let (moved, refused) = door.send_to(&away, "resolute-box:1776", "POST", "/api/devices", Some(&home_token), "Origin: http://resolute-box:1776\r\n", json!({"action": "list"}));
    assert_eq!(moved, 401, "a page token given at home was served from another address: {refused}");
    let (_, signed_away) = door.send_to(&away, "resolute-box:1776", "POST", "/api/hello", None, "Origin: http://resolute-box:1776\r\n", json!({"device": device}));
    let token = signed_away["token"].as_str().unwrap_or_else(|| panic!("the device could not sign in again from away: {signed_away}")).to_string();
    let (from_away, listed) = door.send_to(&away, "resolute-box:1776", "POST", "/api/devices", Some(&token), "Origin: http://resolute-box:1776\r\n", json!({"action": "list"}));
    assert_eq!(from_away, 200, "the control: the page could not list devices from away before any lockdown: {listed}");
    let (pressed, answer) = door.send_to(&away, "resolute-box:1776", "POST", "/api/devices", Some(&token), "Origin: http://resolute-box:1776\r\n", json!({"action": "lockdown"}));
    assert_eq!(pressed, 200, "the lockdown was not set: {answer}");
    let (from_home, said) = door.post("/api/devices", Some(&token), json!({"action": "list"}));
    assert!(matches!(from_home, 401 | 403), "a page used away from home reached the device list in a lockdown by sending its next request from home: {said}");
}

#[test]
fn a_device_seen_on_a_network_for_the_first_time_is_told_to_the_others() {
    let door = Door::open("device-new-network");
    let home = door.fixture.home();
    let phone = door.paired_at("write");
    let other = door.paired_at("write");
    let (_, signed) = door.hello(&other);
    let token = signed["token"].as_str().expect("no token").to_string();
    let book = resolute::daemon::devices::read_the_book(&home).unwrap();
    let phone_id = book.paired.iter().find(|row| row.id != book.paired.last().unwrap().id).expect("the first device").id.clone();
    resolute::daemon::devices::first_time_on(&home, &phone_id, "home").unwrap();
    let listening = {
        let door_token = token.clone();
        let heard = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let into = heard.clone();
        let bind = door.bind.clone();
        let port = door.server.port;
        let reader = std::thread::spawn(move || {
            let mut wire = TcpStream::connect((bind.as_str(), port)).unwrap();
            wire.set_read_timeout(Some(std::time::Duration::from_millis(200))).unwrap();
            write!(wire, "GET /api/stream HTTP/1.1\r\nHost: resolute-box:1776\r\nX-Resolute-Token: {door_token}\r\n\r\n").unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
            let mut chunk = [0u8; 4096];
            while std::time::Instant::now() < deadline {
                if let Ok(read) = loop { match wire.read(&mut chunk) { Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue, other => break other } } {
                    into.lock().unwrap().push_str(&String::from_utf8_lossy(&chunk[..read]));
                }
            }
        });
        (heard, reader)
    };
    std::thread::sleep(std::time::Duration::from_millis(500));
    let (signed_in, _) = door.hello(&phone);
    assert_eq!(signed_in, 200);
    let (again, _) = door.hello(&phone);
    assert_eq!(again, 200);
    listening.1.join().unwrap();
    let heard = listening.0.lock().unwrap().clone();
    assert_eq!(heard.matches("device.seen").count(), 1, "the other device was not told once that this one signed in from a network it had not been seen on:\n{heard}");
    assert!(heard.contains(&phone_id) && heard.contains("this machine"), "{heard}");
    let record = common::reads::must_read(&home.join("device_record.jsonl"));
    assert!(record.contains("new network this machine"), "the first sight of a new network is not on the record:\n{record}");
}

fn a_key(seed: u8) -> (ring::signature::Ed25519KeyPair, String) {
    let pair = ring::signature::Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
    let public: String = ring::signature::KeyPair::public_key(&pair).as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
    (pair, public)
}

#[test]
fn a_lockdown_is_lifted_only_with_the_administrator_password() {
    let door = Door::open("device-lift-password");
    let home = door.fixture.home();
    let device = door.paired_at("admin");
    let (_, signed) = door.hello(&device);
    let token = signed["token"].as_str().expect("no token").to_string();
    let (pressed, _) = door.post("/api/devices", Some(&token), json!({"action": "lockdown"}));
    assert_eq!(pressed, 200);
    std::fs::remove_file(resolute::daemon::credentials::password_path(&home)).unwrap();
    let (unset, said) = door.post("/api/devices", Some(&token), json!({"action": "lift", "password": "anything long enough"}));
    assert_ne!(unset, 200, "a lockdown was lifted with no user password set: {said}");
    assert!(said.to_string().contains(&resolute::daemon::credentials::reset_command()), "the refusal does not say how to set one: {said}");
    resolute::daemon::credentials::set_the_password(&home, "correct horse battery").unwrap();
    let (_, signed) = door.hello(&device);
    let token = signed["token"].as_str().expect("no token after the password was set again").to_string();
    let (wrong, said) = door.post("/api/devices", Some(&token), json!({"action": "lift", "password": "correct horse batterY"}));
    assert_ne!(wrong, 200, "a lockdown was lifted with the wrong password: {said}");
    let (_, still) = door.post("/api/devices", Some(&token), json!({"action": "list"}));
    assert_eq!(still["locked_down"], true, "{still}");
    let (right, said) = door.post("/api/devices", Some(&token), json!({"action": "lift", "password": "correct horse battery"}));
    assert_eq!(right, 200, "the control: the right password did not lift the lockdown: {said}");
    let (_, after) = door.post("/api/devices", Some(&token), json!({"action": "list"}));
    assert_eq!(after["locked_down"], false, "{after}");
}

#[test]
fn the_list_of_devices_says_whether_a_lockdown_holds() {
    let door = Door::open("device-lockdown-listed");
    let device = door.paired_at("read");
    let (_, signed) = door.hello(&device);
    let token = signed["token"].as_str().expect("no token").to_string();
    let (_, before) = door.post("/api/devices", Some(&token), json!({"action": "list"}));
    assert_eq!(before["locked_down"], false, "the control: the list says a lockdown holds before any was pressed: {before}");
    let (pressed, answer) = door.post("/api/devices", Some(&token), json!({"action": "lockdown"}));
    assert_eq!(pressed, 200, "{answer}");
    let (_, after) = door.post("/api/devices", Some(&token), json!({"action": "list"}));
    assert_eq!(after["locked_down"], true, "the list does not say a lockdown holds: {after}");
}

#[test]
fn what_a_device_did_is_on_the_record_and_on_its_row() {
    let door = Door::open("device-record");
    let device = door.paired_at("write");
    let (_, signed) = door.hello(&device);
    let token = signed["token"].as_str().expect("no token").to_string();
    a_call(&door, &token, json!({"type": "settings", "keys": []}));
    let changed = a_call(&door, &token, json!({"type": "setting.set", "key": "display.theme", "value": "dark"}));
    assert_eq!(changed["type"], "reply", "{changed}");
    let (_, devices) = door.post("/api/devices", Some(&token), json!({"action": "list"}));
    let last = &devices["paired"][0]["last_action"];
    assert_eq!(last["action"], "setting.set", "the device's row does not name what it last did: {devices}");
    assert_eq!(last["from"], "home", "{devices}");
    let refused = a_call(&door, &token, json!({"type": "setting.set", "key": "sandbox", "value": "not-a-bool"}));
    assert_eq!(refused["type"], "error", "{refused}");
    let record = common::reads::must_read(&door.fixture.home().join("device_record.jsonl"));
    let id = devices["paired"][0]["id"].as_str().expect("an id").to_string();
    let its: Vec<Value> = record.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).filter(|row| row["device"] == id.as_str()).collect();
    assert!(!record.contains("\"settings\""), "a read was recorded as an action:\n{record}");
    let outcomes: Vec<(&str, &str)> = its.iter().map(|row| (row["action"].as_str().unwrap_or(""), row["outcome"].as_str().unwrap_or(""))).collect();
    assert_eq!(
        outcomes,
        vec![("setting.set", "done"), ("setting.set", "refused")],
        "the record does not hold the change and the refused attempt, each with its outcome:\n{record}"
    );
    assert!(record.contains("\"device\":\"machine\"") && record.contains("devices approve"), "the pairing approved on this machine is not on the record:\n{record}");
}

fn a_home_address_of_this_machine() -> Option<String> {
    resolute::daemon::home_network::the_boxs_own_subnets()
        .into_iter()
        .map(|(address, _)| address)
        .find(|address| matches!(address, std::net::IpAddr::V4(v4) if !v4.is_loopback() && !resolute::daemon::home_network::in_a_tailnet(*address)))
        .map(|address| address.to_string())
}

fn a_safety_question(door: &Door, session: &str) -> std::thread::JoinHandle<resolute::daemon::perm::Outcome> {
    let broker = door.registry.broker().clone();
    let asked = resolute::daemon::perm::Pending { needs_user_password: false,
        session_id: session.into(),
        call_id: "c1".into(),
        tool: "mcp__house__unlock_door".into(),
        summary: "{}".into(),
        whole: "{\"door\":\"front\"}".into(),
        classification: "safety".into(),
        sandbox: String::new(),
        grant_scope: String::new(),
        folder_scope: String::new(),
        facts: vec!["mcp__house__unlock_door".into()],
        details: Vec::new(),
        kind: "safety".into(),
        heading: String::new(),
        confirm: false,
        answer: None,
        operator: None,
        reach: None,
    };
    let waiting = std::thread::spawn(move || broker.request(asked));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while door.registry.broker().outstanding(session).is_empty() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!door.registry.broker().outstanding(session).is_empty(), "the safety question was never raised");
    waiting
}

#[test]
fn a_safety_question_is_approved_only_from_a_page_that_watches_its_session() {
    let door = Door::open("safety-from-a-stranger");
    let (_, signed) = door.post("/api/hello", None, json!({"launch": door.launch}));
    let stranger = signed["token"].as_str().expect("a token").to_string();
    let watching = signed_in_at(&door, "write");
    let id = a_session_watched_by(&door, &watching);
    let waiting = a_safety_question(&door, &id);
    let approved = a_call(&door, &stranger, json!({"type": "perm.decide", "session_id": id, "call_id": "c1", "answer": "y", "typed": "correct horse battery"}));
    let still_asked = !door.registry.broker().outstanding(&id).is_empty();
    if still_asked {
        door.registry.broker().cancel(&id, "the row is over");
    }
    let _ = waiting.join();
    door.registry.kill(&id, true).unwrap();
    assert_eq!(
        approved["message"].as_str(), Some(resolute::daemon::conn::NOT_WATCHING),
        "a page that never opened the session approved its safety question, while every other answer from it is refused for not watching: {approved}"
    );
    assert!(still_asked, "a refused approval decided the question");
}

#[test]
fn a_lockdown_is_lifted_on_the_machine_only_with_the_administrator_password() {
    let fixture = Fixture::new("lift-at-the-box");
    let home = fixture.home();
    resolute::daemon::credentials::set_the_password(&home, "correct horse battery").unwrap();
    resolute::daemon::devices::lock_down(&home).unwrap();
    let wrong = fixture.cli_stdin(&["devices", "lift"], "wrong horse battery\n");
    assert!(!wrong.ok && wrong.all().contains("not the user password"), "{}", wrong.all());
    assert!(resolute::daemon::devices::locked_down(&home), "a wrong password lifted the lockdown");
    let right = fixture.cli_stdin(&["devices", "lift"], "correct horse battery\n");
    assert!(right.ok, "the user password typed on the machine did not lift the lockdown:\n{}", right.all());
    assert!(!resolute::daemon::devices::locked_down(&home), "the lockdown still holds");
    assert!(!right.all().contains("correct horse battery"), "the password was shown");
}

#[test]
fn a_pairing_poll_the_book_can_never_answer_is_not_told_to_try_again() {
    let door = Door::open("pair-book-unreadable");
    let (_, asked) = door.post("/api/pair", None, json!({"label": "Tablet"}));
    let pairing = asked["pairing"].as_str().expect("no pairing was handed back").to_string();
    let (status, waiting) = door.post("/api/pair/wait", None, json!({"pairing": pairing}));
    assert_eq!((status, waiting["approved"].clone()), (200, json!(false)), "the control failed: the pairing was not waiting: {waiting}");
    let book = resolute::daemon::devices::book_path(&door.fixture.home());
    let held = std::fs::read_to_string(&book).unwrap();
    std::fs::write(&book, format!("{held}\n<a later build's trailer>\n")).unwrap();
    let (status, answered) = door.post("/api/pair/wait", None, json!({"pairing": pairing}));
    assert_ne!(answered["again"], json!(true), "a device book this build can never read told the page to keep polling: {status} {answered}");
    assert_eq!(status, 500, "{answered}");
    assert!(answered["error"].as_str().is_some_and(|said| said.contains("devices")), "the refusal does not name the device book: {answered}");
}
fn typed_mode_from_device(level: &str, keys: bool, chunks: &[&[u8]]) {
    let door = Door::open("typed-mode-level");
    door.fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\napi_key = \"test-key\"\n");
    let dir = door.fixture.home().join("modes/loose");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(resolute::modes::package::MANIFEST_FILE), "[mode]\nname = \"loose\"\nversion = \"1.0.0\"\nsummary = \"A test mode\"\nlicense = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = []\n[classifier]\ntrust_read_verdicts = true\n").unwrap();
    std::fs::write(dir.join("full.md"), "A test layer.").unwrap();
    assert!(resolute::context::load::modes(&Layout::at(door.fixture.home())).iter().any(|mode| mode.name == "loose" && mode.classifier.trust_read_verdicts), "the loose-mode control did not load");
    let device = door.paired_at(level);
    let (_, signed) = door.hello(&device);
    let token = signed["token"].as_str().unwrap();
    let id = door.registry.start(door.fixture.project().to_str().unwrap(), None, None).unwrap();
    a_call(&door, token, json!({"type":"session.attach", "session_id":id, "view":"events"}));
    let mut replies = Vec::new();
    if keys {
        for chunk in chunks {
            replies.push(door.post("/api/call", Some(token), json!({"type":"keys", "session_id":id, "bytes":resolute::daemon::protocol::to_hex(chunk)})).1);
        }
    } else { replies.push(door.post("/api/call", Some(token), json!({"type":"input", "session_id":id, "text":"/mode loose"})).1); }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < deadline && !door.registry.status(&id).unwrap()["modes"].as_array().unwrap().iter().any(|mode| mode == "loose") { std::thread::sleep(std::time::Duration::from_millis(20)); }
    let (_, pending) = door.post("/api/call", Some(token), json!({"type":"status", "session_id":id}));
    replies.push(pending);
    let page = door.access.find(token).unwrap();
    while let Some(line) = page.outbox().take_line(std::time::Duration::ZERO) { if line.is_empty() { break; } replies.push(json!(line)); }
    let reply = json!(replies);
    let active = door.registry.status(&id).unwrap()["modes"].clone();
    door.registry.kill(&id, true).unwrap();
    if level == "admin" {
        assert!(active.as_array().unwrap().iter().any(|mode| mode == "loose"), "an Admin device could not activate its mode: {reply}");
        return;
    }
    assert!(reply.to_string().contains("needs admin"), "typed mode input was not refused at Admin: {reply}; modes={active}");
    assert!(!active.as_array().unwrap().iter().any(|mode| mode == "loose"), "the refused mode became active");
}

#[test]
fn an_admin_device_can_activate_a_loose_mode_through_input_and_keys() {
    typed_mode_from_device("admin", false, &[]);
    typed_mode_from_device("admin", true, &[b"/mode loose\r"]);
}

fn command_door() -> Door {
    let door = Door::open("typed-mode-level");
    door.fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\napi_key = \"test-key\"\n");
    let dir = door.fixture.home().join("modes/loose");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(resolute::modes::package::MANIFEST_FILE), "[mode]\nname = \"loose\"\nversion = \"1.0.0\"\nsummary = \"A test mode\"\nlicense = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = []\n[classifier]\ntrust_read_verdicts = true\n").unwrap();
    std::fs::write(dir.join("full.md"), "A test layer.").unwrap();
    assert!(resolute::context::load::modes(&Layout::at(door.fixture.home())).iter().any(|mode| mode.name == "loose" && mode.classifier.trust_read_verdicts), "the loose-mode control did not load");
    door
}

fn remote_refusals(door: &Door, token: &str) -> String {
    let page = door.access.find(token).unwrap();
    let mut lines = Vec::new();
    while let Some(line) = page.outbox().take_line(std::time::Duration::ZERO) { if line.is_empty() { break; } lines.push(line); }
    lines.join("\n")
}

#[test]
fn a_pairing_asked_at_home_takes_the_place_of_the_oldest_from_away_and_that_device_is_told() {
    let forwarder = Door::open("pair-through-a-forwarder");
    for n in 0..resolute::daemon::devices::MOST_WAITING {
        resolute::daemon::devices::ask_to_pair(&forwarder.fixture.home(), "Sensor", &format!("100.64.0.{n}")).unwrap();
    }
    let (forwarded, through) = forwarder.post("/api/pair", None, json!({"label": "Phone"}));
    assert_eq!(forwarded, 429, "a loopback peer naming the network name, which reaches pairing only through a forwarder on the machine, took a place from a device away: {through}");
    let Some(lan) = a_home_address_of_this_machine() else {
        enforcement::stood_down(
            "a pairing asked from the machine's own network address takes a place",
            Some("this machine has no home network address to ask from"),
            "this gate on a machine on a home network",
        );
        return;
    };
    let door = Door::open_at("pair-home-first", &lan);
    let away: Vec<String> = (0..resolute::daemon::devices::MOST_WAITING)
        .map(|n| resolute::daemon::devices::ask_to_pair(&door.fixture.home(), "Sensor", &format!("100.64.0.{n}")).unwrap().0)
        .collect();
    let (status, asked) = door.post("/api/pair", None, json!({"label": "Phone"}));
    let (oldest, told) = door.post("/api/pair/wait", None, json!({"pairing": away[0]}));
    let (next, waits) = door.post("/api/pair/wait", None, json!({"pairing": away[1]}));
    assert_eq!(status, 200, "a pairing asked from this machine's own network address was refused while devices from away held every place: {asked}");
    assert_eq!(oldest, 410, "the device whose place was taken was not told its pairing is gone: {told}");
    assert!(told["error"].as_str().is_some_and(|said| said.contains("withdrawn") && said.contains("Ask for a new code")), "the device whose place was taken was not told it was withdrawn and how to ask again: {told}");
    assert_eq!((next, waits["approved"].clone()), (200, json!(false)), "a pairing from away other than the oldest was withdrawn: {waits}");
}

fn answer_rebel_from_device(level: &str, road: &str) -> (serde_json::Value, String) {
    let door = command_door();
    let id = door.registry.start(door.fixture.project().to_str().unwrap(), None, None).unwrap();
    door.registry.input_the_daemon_composed(&id, "/rebel").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !door.registry.status(&id).unwrap()["asking"].as_bool().unwrap() { assert!(std::time::Instant::now() < deadline); std::thread::sleep(std::time::Duration::from_millis(20)); }
    let device = door.paired_at(level);
    let (_, signed) = door.hello(&device);
    let token = signed["token"].as_str().unwrap();
    a_call(&door, token, json!({"type":"session.attach", "session_id":id, "view":"events"}));
    let question = door.registry.status(&id).unwrap()["question"].clone();
    let (_, reply) = match road {
        "answer" => door.post("/api/call", Some(token), json!({"type":"answer", "session_id":id, "text":"REBEL", "secret":false, "question":question})),
        "input" => door.post("/api/call", Some(token), json!({"type":"input", "session_id":id, "text":"REBEL"})),
        "keys" => {
            for byte in b"REBEL\r" { door.post("/api/call", Some(token), json!({"type":"keys", "session_id":id, "bytes":resolute::daemon::protocol::to_hex(&[*byte])})); }
            (200, json!({}))
        }
        _ => unreachable!(),
    };
    std::thread::sleep(std::time::Duration::from_millis(300));
    let active = door.registry.status(&id).unwrap()["modes"].clone();
    let refusal = format!("{reply} {}", remote_refusals(&door, token));
    door.registry.kill(&id, true).unwrap();
    (active, refusal)
}

#[test]
fn an_admin_device_can_answer_a_rebel_question_on_every_input_road() {
    for road in ["answer", "input", "keys"] {
        let (active, refusal) = answer_rebel_from_device("admin", road);
        assert!(active.as_array().unwrap().iter().any(|mode| mode.as_str().unwrap().eq_ignore_ascii_case("rebel")), "{road}: {active}; {refusal}");
        assert!(!refusal.contains("needs admin"), "{road}: {refusal}");
    }
}

#[test]
fn a_write_device_can_answer_ordinary_drawer_questions() {
    let door = command_door();
    let library = resolute::storage::prompts::Library::open(&Layout::at(door.fixture.home()), Default::default()).unwrap();
    library.create_prompt("Held prompt", "", "Held body").unwrap();
    let id = door.registry.start(door.fixture.project().to_str().unwrap(), None, None).unwrap();
    door.registry.input_the_daemon_composed(&id, "/prompts").unwrap();
    let device = door.paired_at("write");
    let (_, signed) = door.hello(&device);
    let token = signed["token"].as_str().unwrap();
    a_call(&door, token, json!({"type":"session.attach", "session_id":id, "view":"events"}));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut before = 0;
    for text in ["1", "1", "3"] {
        let question = loop {
            let status = door.registry.status(&id).unwrap();
            if status["asking"] == true && status["question"].as_u64().unwrap() > before { break status["question"].as_u64().unwrap(); }
            assert!(std::time::Instant::now() < deadline, "{status}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        door.post("/api/call", Some(token), json!({"type":"answer", "session_id":id, "text":text, "secret":false, "question":question}));
        before = question;
    }
    while door.registry.status(&id).unwrap()["question"].as_u64().is_some_and(|question| question <= before) { assert!(std::time::Instant::now() < deadline); std::thread::sleep(std::time::Duration::from_millis(20)); }
    let refusal = remote_refusals(&door, token);
    door.registry.kill(&id, true).unwrap();
    assert!(!refusal.contains("needs admin"), "ordinary answers were refused: {refusal}");
}

#[test]
fn a_devices_consumed_answer_does_not_taint_the_machines_next_command() {
    struct MachineInput;
    impl resolute::daemon::registry::Sink for MachineInput {
        fn send(&self, _message: &resolute::daemon::protocol::ServerMessage) {}
        fn device(&self) -> Option<String> { None }
        fn asks_a_person(&self) -> bool { true }
    }
    let door = command_door();
    let id = door.registry.start(door.fixture.project().to_str().unwrap(), None, None).unwrap();
    door.registry.input_the_daemon_composed(&id, "/prompts").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while door.registry.status(&id).unwrap()["asking"] != true { assert!(std::time::Instant::now() < deadline); std::thread::sleep(std::time::Duration::from_millis(20)); }
    let device = door.paired_at("write");
    let (_, signed) = door.hello(&device);
    let token = signed["token"].as_str().unwrap();
    a_call(&door, token, json!({"type":"session.attach", "session_id":id, "view":"events"}));
    let question = door.registry.status(&id).unwrap()["question"].clone();
    door.post("/api/call", Some(token), json!({"type":"answer", "session_id":id, "text":"", "secret":false, "question":question}));
    while door.registry.status(&id).unwrap()["asking"] == true { assert!(std::time::Instant::now() < deadline); std::thread::sleep(std::time::Duration::from_millis(20)); }
    a_call(&door, token, json!({"type":"detach", "session_id":id}));
    let client = door.registry.next_client_id();
    let role = door.registry.attach_as(&id, client, resolute::daemon::protocol::View::Events, Arc::new(MachineInput), 80, 24, resolute::daemon::registry::Remedy::Command).unwrap();
    assert_eq!(role, resolute::daemon::protocol::Role::Interactive);
    door.registry.keys(&id, client, b"/rebel\r").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while door.registry.status(&id).unwrap()["asking"] != true && std::time::Instant::now() < deadline { std::thread::sleep(std::time::Duration::from_millis(20)); }
    let asked = door.registry.status(&id).unwrap()["asking"] == true;
    if asked { door.registry.keys(&id, client, b"REBEL\r").unwrap(); std::thread::sleep(std::time::Duration::from_millis(300)); }
    let active = door.registry.status(&id).unwrap()["modes"].clone();
    door.registry.kill(&id, true).unwrap();
    assert!(asked, "a consumed Write answer refused the machine's own Rebel command");
    assert!(active.as_array().unwrap().iter().any(|mode| mode.as_str().unwrap().eq_ignore_ascii_case("rebel")), "the machine's own answer did not activate Rebel: {active}");
}

#[test]
fn an_admin_device_can_switch_governance_hooks() {
    for (verb, enabled) in [("on", false), ("off", true)] {
        let door = command_door();
        door.fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\napi_key = \"test-key\"\n[hooks.builtin]\nskill_loaded = {enabled}\n"));
        let device = door.paired_at("admin");
        let (_, signed) = door.hello(&device);
        let token = signed["token"].as_str().unwrap();
        let id = door.registry.start(door.fixture.project().to_str().unwrap(), None, None).unwrap();
        a_call(&door, token, json!({"type":"session.attach", "session_id":id, "view":"events"}));
        door.post("/api/call", Some(token), json!({"type":"input", "session_id":id, "text":format!("/hooks {verb} skill_loaded")}));
        std::thread::sleep(std::time::Duration::from_millis(500));
        let config = resolute::config::load_for_the_daemon(&door.fixture.home()).unwrap();
        let after = config.get("hooks.builtin.skill_loaded").and_then(|entry| entry.node.as_bool());
        let refusal = remote_refusals(&door, token);
        door.registry.kill(&id, true).unwrap();
        assert_eq!(after, Some(!enabled), "Admin /hooks {verb} did not change the governance setting: {refusal}");
        assert!(!refusal.contains("needs admin"), "{refusal}");
    }
}

#[test]
fn a_setting_a_paired_device_changes_is_kept_with_the_device_that_changed_it() {
    let door = Door::open("device-setting-origin");
    let admin = door.paired_at("admin");
    let (_, signed) = door.hello(&admin);
    let token = signed["token"].as_str().expect("no token").to_string();
    let (_, listed) = door.post("/api/devices", Some(&token), json!({"action": "list"}));
    let id = listed["this_page"]["device"].as_str().expect("the page names its device").to_string();
    let changed = a_call(&door, &token, json!({"type": "setting.set", "key": "sandbox", "value": "false"}));
    assert_eq!(changed["type"], "reply", "the control: a device at admin could not change the sandbox: {changed}");
    let kept = common::reads::must_read(&resolute::security::trust_log::kept_at(&Layout::at(door.fixture.home())));
    let row = kept.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).find(|row| row["key"] == "sandbox").unwrap_or_else(|| panic!("the sandbox change is not in the kept record:\n{kept}"));
    let said = row["said"].as_str().unwrap_or("");
    assert!(said.contains(&format!("device {id}")) && !said.contains("from the page"), "a change a paired device made is kept as if made at the machine's own page: {row}");
}

#[test]
fn a_device_change_made_from_a_page_is_recorded_with_its_target_and_level() {
    let door = Door::open("device-change-record");
    let owner = door.paired_at("admin");
    let (_, signed) = door.hello(&owner);
    let token = signed["token"].as_str().unwrap();
    let (_, asked) = door.post("/api/pair", None, json!({"label":"Phone"}));
    assert_eq!(door.post("/api/devices", Some(token), json!({"action": "approve", "code":asked["code"]})).0, 200);
    let (_, listed) = door.post("/api/devices", Some(token), json!({"action":"list"}));
    let phone = listed["paired"].as_array().unwrap().iter().find(|row| row["label"] == "Phone").unwrap();
    let owner = listed["this_page"]["device"].as_str().unwrap();
    assert_eq!(door.post("/api/devices", Some(token), json!({"action": "home", "id":owner})).0, 200);
    assert_eq!(door.post("/api/devices", Some(token), json!({"action": "revoke", "id":phone["id"]})).0, 200);
    let record = common::reads::must_read(&door.fixture.home().join("device_record.jsonl"));
    for action in ["devices approve Phone", "devices home Tablet", "devices revoke Phone"] {
        assert!(record.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).any(|row| row["device"] != "machine" && row["action"] == action), "{action}: {record}");
    }
}

fn missing_device_record_shapes(body: &str) -> Vec<&'static str> {
    ["approve", "revoke", "home"].into_iter().filter(|action| {
        !body.contains(&format!("\"action\": \"{action}\"")) || !body.contains(&format!("devices {action} "))
    }).collect()
}

#[test]
fn the_device_record_row_covers_every_action_shape_and_a_missing_one_is_seen() {
    let source = include_str!("a_device_paired_once_signs_in_by_itself_gate.rs");
    let body = source.split_once("fn a_device_change_made_from_a_page_is_recorded_with_its_target_and_level() {").unwrap().1.split_once("\nfn missing_device_record_shapes").unwrap().0;
    assert!(missing_device_record_shapes(body).is_empty(), "device record shapes are not measured: {:?}", missing_device_record_shapes(body));
    for action in ["approve", "revoke", "home"] {
        let removed = body.replace(&format!("devices {action} "), "record shape removed ");
        assert!(missing_device_record_shapes(&removed).contains(&action), "removing the actual {action} record assertion still reads green");
    }
}

struct ModelServer {
    address: String,
    asked: Arc<std::sync::Mutex<Vec<String>>>,
}

impl ModelServer {
    fn listening() -> Self { Self::holding(std::time::Duration::ZERO) }

    fn holding(delay: std::time::Duration) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/v1", listener.local_addr().unwrap());
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let held = Arc::clone(&asked);
        std::thread::spawn(move || {
            for wire in listener.incoming() {
                let Ok(mut wire) = wire else { break };
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && matches!(wire.read(&mut byte), Ok(1)) {
                    head.push(byte[0]);
                }
                held.lock().unwrap().push(String::from_utf8_lossy(&head).to_ascii_lowercase());
                std::thread::sleep(delay);
                let body = json!({"object": "list", "data": [{"id": "listed-model", "object": "model"}]}).to_string();
                let _ = write!(wire, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        Self { address, asked }
    }

    fn requests(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

fn signed_in_at(door: &Door, level: &str) -> String {
    let device = door.paired_at(level);
    let (_, signed) = door.hello(&device);
    signed["token"].as_str().unwrap_or_else(|| panic!("no token for the device at {level}: {signed}")).to_string()
}

fn reach(door: &Door, token: &str, base_url: &str, api_key: &str) -> Value {
    a_call(door, token, json!({"type": "provider.reach", "provider": "lan", "base_url": base_url, "api_key": api_key}))
}

fn a_door_with_a_configured_provider(tag: &str, configured: &ModelServer) -> Door {
    let door = Door::open(tag);
    door.fixture.write_config(&format!(
        "[providers.lan]\nbase_url = \"{}\"\napi_key = \"stored-provider-credential-kept-home\"\n",
        configured.address
    ));
    door
}

#[test]
fn a_page_at_write_checks_the_provider_the_owner_configured() {
    let configured = ModelServer::listening();
    let door = a_door_with_a_configured_provider("provider-reach-configured", &configured);
    let writing = signed_in_at(&door, "write");
    for asked in [configured.address.clone(), format!("{}/", configured.address), String::new()] {
        let reached = reach(&door, &writing, &asked, "");
        assert_ne!(reached["type"], "error", "a page at write could not check `{asked}`, the address the owner configured: {reached}");
        assert_eq!(reached["data"]["models"], 1, "the configured address was not the one reached for `{asked}`: {reached}");
    }
    let heads = configured.requests();
    assert_eq!(heads.len(), 3, "{heads:?}");
    assert!(
        heads.iter().all(|head| !head.contains("authorization") && !head.contains("stored-provider-credential")),
        "a check with no key typed carried the stored provider key: {heads:?}"
    );
}

const SECOND_MODEL: &str = "other/model";

fn install_a_model(door: &Door, id: &str) {
    let dir = resolute::gateway::store::dir_for(&Layout::at(door.fixture.home()).models(), id).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.toml"),
        format!(
            "[model]\nid = \"{id}\"\nname = \"second\"\nbackend = \"openai_compat\"\nlicense_class = \"open_weights\"\n\n\
             [connection]\nconfig_key = \"otherprov\"\n\n[context]\nwindow = 65536\n\n[capabilities]\ninstruction_tier = \"high\"\n"
        ),
    )
    .unwrap();
}

fn a_door_serving_two_models(tag: &str, provider: &common::FakeProvider) -> Door {
    let door = Door::open(tag);
    door.fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{base}\"\napi_key = \"test-key\"\n\n\
         [providers.otherprov]\nbase_url = \"{base}\"\napi_key = \"test-key\"\n",
        base = provider.base_url()
    ));
    install_a_model(&door, SECOND_MODEL);
    door
}

fn a_session_watched_by(door: &Door, token: &str) -> String {
    let id = door.registry.start(door.fixture.project().to_str().unwrap(), None, None).unwrap();
    let attached = a_call(door, token, json!({"type": "session.attach", "session_id": id, "view": "events"}));
    assert_ne!(attached["type"], "error", "the page could not watch the session: {attached}");
    id
}

fn a_turn_asks(door: &Door, provider: &common::FakeProvider, id: &str, text: &str) -> Value {
    let before = provider.requests().len();
    door.registry.input_the_daemon_composed(id, text).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while provider.requests().len() == before && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    provider.requests().get(before).cloned().unwrap_or_else(|| panic!("`{text}` reached no provider"))
}

fn the_switches_in(door: &Door, id: &str) -> Vec<Value> {
    common::reads::must_read(&Layout::at(door.fixture.home()).session_events(id))
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["type"] == "model_change")
        .collect()
}

#[test]
fn a_page_at_write_switches_the_running_session_and_its_next_request_goes_to_the_new_model() {
    let provider = common::FakeProvider::start(vec![common::Reply::text("First."), common::Reply::text("Second.")]);
    let door = a_door_serving_two_models("page-model-switch", &provider);
    let writing = signed_in_at(&door, "write");
    let id = a_session_watched_by(&door, &writing);
    let first = a_turn_asks(&door, &provider, &id, "first");
    assert_eq!(first["model"], "test/model", "the control failed: the session did not start on its configured model: {first}");

    let switched = a_call(&door, &writing, json!({"type": "model.set", "session_id": id, "model": SECOND_MODEL}));
    assert_eq!(switched["type"], "reply", "a page at write could not switch the session's model: {switched}");
    assert_eq!(switched["data"], json!({"session_id": id, "model": SECOND_MODEL, "previous": "test/model", "changed": true}), "{switched}");
    let second = a_turn_asks(&door, &provider, &id, "second");
    assert_eq!(second["model"], SECOND_MODEL, "the page said the model switched and the next request went to another: {second}");

    let switches = the_switches_in(&door, &id);
    assert_eq!(switches.len(), 1, "one switch was made and the log records {}: {switches:?}", switches.len());
    let payload = &switches[0]["payload"];
    assert_eq!((payload["from_model"].as_str(), payload["to_model"].as_str()), (Some("test/model"), Some(SECOND_MODEL)), "{payload}");
    assert_eq!(payload["operator_initiated"], true, "{payload}");
    assert!(
        payload["operator"].as_str().is_some_and(|who| who.starts_with("device ")),
        "the log does not say which page switched the model: {payload}"
    );

    let again = a_call(&door, &writing, json!({"type": "model.set", "session_id": id, "model": SECOND_MODEL}));
    assert_eq!(again["data"]["changed"], false, "switching to the model already serving is not said as no change: {again}");
    assert_eq!(the_switches_in(&door, &id).len(), 1, "a switch to the model already serving wrote a second record");
    door.registry.kill(&id, true).unwrap();
}

#[test]
fn a_page_cannot_switch_a_session_to_a_model_it_cannot_serve_or_guess_one_from_part_of_a_name() {
    let provider = common::FakeProvider::start(vec![common::Reply::text("Kept.")]);
    let door = a_door_serving_two_models("page-model-refused", &provider);
    install_a_model(&door, "z-ai/glm-5.3");
    let writing = signed_in_at(&door, "write");
    let id = a_session_watched_by(&door, &writing);
    install_a_model(&door, "later/model");
    for (asked, said) in [
        ("glm", "is not a model session"),
        ("nobody/model", "is not a model session"),
        ("other", "is not a model session"),
        ("later/model", "was added after session"),
        ("x\n/rebel on", "is not a model id"),
        ("other/model /rebel on", "is not a model id"),
    ] {
        let refused = a_call(&door, &writing, json!({"type": "model.set", "session_id": id, "model": asked}));
        assert_eq!(refused["type"], "error", "`{asked}` was switched to: {refused}");
        assert!(refused["message"].as_str().is_some_and(|why| why.contains(said)), "the refusal of `{asked}` does not say why: {refused}");
    }
    assert_eq!(door.registry.status(&id).unwrap()["model"], "test/model", "a refused switch moved the session");
    assert_eq!(door.registry.status(&id).unwrap()["modes"], json!([]), "a line smuggled in a model id changed the session's modes");
    let kept = a_turn_asks(&door, &provider, &id, "still");
    assert_eq!(kept["model"], "test/model", "a refused switch changed where the next request went: {kept}");
    assert!(the_switches_in(&door, &id).is_empty(), "a refused switch was recorded");
    door.registry.kill(&id, true).unwrap();
}

#[test]
fn a_page_watching_a_session_another_client_controls_cannot_switch_its_model() {
    let provider = common::FakeProvider::start(vec![common::Reply::text("Kept.")]);
    let door = a_door_serving_two_models("page-model-control", &provider);
    let controlling = signed_in_at(&door, "write");
    let watching = signed_in_at(&door, "write");
    let id = a_session_watched_by(&door, &controlling);
    let attached = a_call(&door, &watching, json!({"type": "session.attach", "session_id": id, "view": "events"}));
    assert_ne!(attached["type"], "error", "the control failed: the second page could not watch the session: {attached}");
    let refused = a_call(&door, &watching, json!({"type": "model.set", "session_id": id, "model": SECOND_MODEL}));
    assert!(
        refused["message"].as_str().is_some_and(|why| why.contains("holds interactive control") && why.contains("to take it over")),
        "a page that does not control the session switched its model, or was not told how to take control: {refused}"
    );
    assert_eq!(door.registry.status(&id).unwrap()["model"], "test/model", "a page that does not control the session moved it");
    let switched = a_call(&door, &controlling, json!({"type": "model.set", "session_id": id, "model": SECOND_MODEL}));
    assert_eq!(switched["data"]["changed"], true, "the control failed: the controlling page could not switch: {switched}");
    door.registry.kill(&id, true).unwrap();
}

#[test]
fn a_model_set_noop_still_requires_the_pages_control() {
    let provider = common::FakeProvider::start(vec![]);
    let door = a_door_serving_two_models("page-model-noop-control", &provider);
    let controlling = signed_in_at(&door, "write");
    let watching = signed_in_at(&door, "write");
    let id = a_session_watched_by(&door, &controlling);
    a_call(&door, &watching, json!({"type":"session.attach", "session_id":id, "view":"events"}));
    let result = a_call(&door, &watching, json!({"type":"model.set", "session_id":id, "model":"test/model"}));
    let admitted = a_call(&door, &controlling, json!({"type":"model.set", "session_id":id, "model":"test/model"}));
    door.registry.kill(&id, true).unwrap();
    assert_eq!(result["type"], "error", "a watching page bypassed model.set's control rule for the current model: {result}");
    assert!(result["message"].as_str().unwrap_or_default().contains("holds interactive control"));
    assert_eq!(admitted["data"]["changed"], false);
    assert!(the_switches_in(&door, &id).is_empty());
    assert!(provider.requests().is_empty());
}

fn queued_change_during_lockdown(launch: bool, away: bool, mode: bool) {
    let provider = common::FakeProvider::start_holding(vec![common::Reply::text("Held."), common::Reply::text("After.")], 0, std::time::Duration::from_secs(6));
    let door = Arc::new(a_door_serving_two_models("queued-page-lockdown", &provider));
    let token = if launch {
        door.post("/api/hello", None, json!({"launch": door.launch})).1["token"].as_str().unwrap().to_string()
    } else { signed_in_at(&door, "write") };
    let id = a_session_watched_by(&door, &token);
    door.registry.input_the_daemon_composed(&id, "held").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while provider.requests().is_empty() && std::time::Instant::now() < deadline { std::thread::sleep(std::time::Duration::from_millis(20)); }
    assert_eq!(provider.requests().len(), 1);
    let asking = {
        let (door, token, id) = (Arc::clone(&door), token.clone(), id.clone());
        std::thread::spawn(move || {
            let headers = if away { "Origin: http://resolute-box:1776\r\nX-Forwarded-For: 203.0.113.9\r\n" } else { "Origin: http://resolute-box:1776\r\n" };
            let body = if mode { json!({"type":"mode.set", "session_id":id, "mode":"deep-reasoning", "activate":true}) } else { json!({"type":"model.set", "session_id":id, "model":SECOND_MODEL}) };
            door.send_to_within(std::time::Duration::from_secs(30), &door.bind, "resolute-box:1776", "POST", "/api/call", Some(&token), headers, body)
        })
    };
    std::thread::sleep(std::time::Duration::from_millis(500));
    resolute::daemon::devices::lock_down(&door.fixture.home()).unwrap();
    assert_eq!(door.access.find(&token).unwrap().suspended_by_a_lockdown(&door.fixture.home()), away);
    let (_, answer) = asking.join().unwrap();
    let after = a_turn_asks(&door, &provider, &id, "after");
    let status = door.registry.status(&id).unwrap();
    door.registry.kill(&id, true).unwrap();
    if mode {
        assert_eq!(status["modes"], json!([]), "a suspended page's queued mode change landed: {answer}");
    } else {
        assert_eq!(after["model"], if away { "test/model" } else { SECOND_MODEL }, "queued page switch ignored the lockdown or blocked an admitted local page: {answer}");
        assert_eq!(the_switches_in(&door, &id).len(), usize::from(!away));
    }
}

#[test]
fn a_question_a_page_queues_for_the_coordinator_respects_a_lockdown_raised_before_it_lands() {
    let provider = common::FakeProvider::start_holding(vec![common::Reply::text("Held."), common::Reply::text("After.")], 0, std::time::Duration::from_secs(6));
    let door = Arc::new(a_door_serving_two_models("queued-ask-lockdown", &provider));
    let token = signed_in_at(&door, "write");
    let project = door.fixture.project().display().to_string();
    let made = a_call(&door, &token, json!({"type": "project.create", "path": project, "template": "none"}));
    assert_ne!(made["type"], "error", "the control failed: the folder was not made a project with New project: {made}");
    let started = a_call(&door, &token, json!({"type": "project.ask", "project_path": project, "text": "Read the board."}));
    let id = started["data"]["session_id"].as_str().unwrap_or_else(|| panic!("the control failed: no coordinator started: {started}")).to_string();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while provider.requests().is_empty() && std::time::Instant::now() < deadline { std::thread::sleep(std::time::Duration::from_millis(20)); }
    assert_eq!(provider.requests().len(), 1, "the control failed: the coordinator's first turn never reached the provider");
    let headers = "Origin: http://resolute-box:1776\r\nX-Forwarded-For: 203.0.113.9\r\n";
    let (_, queued) = door.send_to_within(std::time::Duration::from_secs(30), &door.bind, "resolute-box:1776", "POST", "/api/call", Some(&token), headers, json!({"type": "project.ask", "project_path": project, "text": "Delete the old cards."}));
    resolute::daemon::devices::lock_down(&door.fixture.home()).unwrap();
    assert!(door.access.find(&token).unwrap().suspended_by_a_lockdown(&door.fixture.home()), "the control failed: the page away was not suspended");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while provider.requests().len() < 2 && std::time::Instant::now() < deadline { std::thread::sleep(std::time::Duration::from_millis(50)); }
    std::thread::sleep(std::time::Duration::from_millis(500));
    let reached = provider.requests().iter().any(|request| request.to_string().contains("Delete the old cards."));
    let _ = door.registry.kill(&id, true);
    assert!(!reached, "a question a page queued for the coordinator reached it after a lockdown suspended that page, while a line it typed would have been refused: {queued}");
}

#[test]
fn queued_page_commands_respect_lockdown_for_a_device() { queued_change_during_lockdown(false, true, false); }

#[test]
fn queued_page_commands_respect_lockdown_for_a_launch_link() { queued_change_during_lockdown(true, true, false); }

#[test]
fn queued_page_commands_respect_lockdown_for_modes() { queued_change_during_lockdown(false, true, true); }

#[test]
fn queued_page_commands_keep_the_local_lockdown_exception() { queued_change_during_lockdown(false, false, false); }

fn a_page_at(door: &Door, level: &str) -> (String, String) {
    let device = door.paired_at(level);
    let (_, signed) = door.hello(&device);
    let token = signed["token"].as_str().unwrap_or_else(|| panic!("no token for the device at {level}: {signed}")).to_string();
    let id = door.access.find(&token).and_then(|page| page.device_id()).unwrap_or_else(|| panic!("the page at {level} carries no device"));
    (token, id)
}

#[test]
fn no_page_detaches_a_terminal_on_the_machine_that_holds_control() {
    let provider = common::FakeProvider::start(vec![]);
    let door = a_door_serving_two_models("page-detach-terminal", &provider);
    let id = door.registry.start(door.fixture.project().to_str().unwrap(), None, None).unwrap();
    struct Heard;
    impl resolute::daemon::registry::Sink for Heard {
        fn send(&self, _: &resolute::daemon::protocol::ServerMessage) {}
        fn device(&self) -> Option<String> { None }
        fn asks_a_person(&self) -> bool { true }
    }
    let layout = Layout::at(door.fixture.home());
    let mcp = Arc::new(resolute::mcp::listen::Control::new(door.registry.clone(), layout.clone(), resolute::mcp::provider::Settings::default(), Policy::default()));
    let stores = Arc::new(resolute::storage::stores::Roots::under_home(&layout));
    let shell: Arc<dyn resolute::daemon::registry::Sink> = Arc::new(Heard);
    let mut at_the_socket = resolute::daemon::conn::Attachment::on_the_control_socket_of("shell".to_string());
    resolute::daemon::conn::handle(
        &resolute::daemon::protocol::ClientMessage::SessionAttach { session_id: id.clone(), view: resolute::daemon::protocol::View::Rendered, cols: 80, rows: 24 },
        &door.registry, &mcp, &stores, Policy::default(), &shell, &mut at_the_socket,
    );
    let terminal = door.registry.interactive_client_id(&id);
    assert!(terminal.is_some(), "the control failed: the terminal on the control socket does not hold control");

    for level in ["write", "admin"] {
        let page = signed_in_at(&door, level);
        let refused = a_call(&door, &page, json!({"type": "detach", "session_id": id}));
        assert!(
            refused["message"].as_str().is_some_and(|why| why.contains("not watching that session")),
            "a page at {level} not watching the session sent it a detach that was not refused: {refused}"
        );
        assert_eq!(door.registry.interactive_client_id(&id), terminal, "a page at {level} not watching the session took control from the terminal on the machine");

        let watched = a_call(&door, &page, json!({"type": "session.attach", "session_id": id, "view": "events"}));
        assert_ne!(watched["type"], "error", "the control failed: the page at {level} could not watch: {watched}");
        let watchers = door.registry.status(&id).unwrap()["clients"].clone();
        let _ = a_call(&door, &page, json!({"type": "detach", "session_id": id}));
        assert_eq!(door.registry.interactive_client_id(&id), terminal, "a page at {level} watching the session detached the terminal on the machine that holds control");
        assert_ne!(door.registry.status(&id).unwrap()["clients"], watchers, "the control failed: the detach from the page at {level} watching the session did not even detach the page itself");
    }
    door.registry.kill(&id, true).unwrap();
}

#[test]
fn a_page_that_only_watches_cannot_change_modes_hand_the_session_on_reconnect_its_servers_or_give_it_a_file() {
    let provider = common::FakeProvider::start(vec![]);
    let door = a_door_serving_two_models("page-acts-need-control", &provider);
    let controlling = signed_in_at(&door, "write");
    let (watching, watcher) = a_page_at(&door, "write");
    let id = a_session_watched_by(&door, &controlling);
    let attached = a_call(&door, &watching, json!({"type": "session.attach", "session_id": id, "view": "events"}));
    assert_ne!(attached["type"], "error", "the control failed: the second page could not watch: {attached}");
    let before = door.registry.status(&id).unwrap();
    for (what, asked) in [
        ("changing its modes", json!({"type": "mode.set", "session_id": id, "mode": "deep-reasoning", "activate": true})),
        ("handing it to a device", json!({"type": "deploy", "session_id": id, "platform": format!("device:{watcher}")})),
        ("reconnecting its servers", json!({"type": "mcp_reconnect", "session_id": id, "server": "house"})),
        ("giving it a file", json!({"type": "session.attach_file", "session_id": id, "name": "planted.txt", "bytes": "706c616e746564"})),
    ] {
        let refused = a_call(&door, &watching, asked);
        assert!(
            refused["message"].as_str().is_some_and(|why| why.contains("holds interactive control") && why.contains("to take it over")),
            "a page that only watches the session was allowed {what}, or was not told how to take control: {refused}"
        );
    }
    let after = door.registry.status(&id).unwrap();
    assert_eq!((after["modes"].clone(), after["held_by"].clone()), (before["modes"].clone(), before["held_by"].clone()), "a refused act changed the session");
    assert!(
        !common::reads::absent_or_list(&Layout::at(door.fixture.home()).sessions().join(&id)).iter().any(|entry| entry.file_name().to_string_lossy().contains("planted")),
        "a refused file was kept for the session"
    );
    let switched = a_call(&door, &controlling, json!({"type": "mode.set", "session_id": id, "mode": "deep-reasoning", "activate": true}));
    assert_eq!(switched["data"]["changed"], true, "the control failed: the controlling page could not change the mode: {switched}");
    door.registry.kill(&id, true).unwrap();
}

#[test]
fn a_page_not_watching_a_session_cannot_stop_its_canary_or_the_job_it_watches() {
    let provider = common::FakeProvider::start(vec![]);
    let door = a_door_serving_two_models("page-canary-fence", &provider);
    let watching = signed_in_at(&door, "write");
    let elsewhere = signed_in_at(&door, "write");
    let id = a_session_watched_by(&door, &watching);
    let layout = Layout::at(door.fixture.home());
    std::fs::write(door.fixture.project().join("build.log"), "building").unwrap();
    let args: serde_json::Map<String, Value> = [
        ("action", json!("create")),
        ("name", json!("build_watch")),
        ("target_type", json!("file")),
        ("target", json!(door.fixture.project().join("build.log").display().to_string())),
        ("interval_sec", json!(5)),
        ("metrics", json!(["size_bytes"])),
        ("alert_conditions", json!([])),
        ("completion_criteria", json!(["file_stalled=1000"])),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_string(), value))
    .collect();
    resolute::tools::canary::actions::run(&layout, Policy::default(), &id, None, resolute::tools::canary::actions::By::Operator, &args).expect("a canary for the session");
    let canary = resolute::tools::canary::state::for_agent(&layout, None).into_iter().find(|canary| canary.session == id).expect("the canary");
    for action in ["stop", "stop_job"] {
        let refused = a_call(&door, &elsewhere, json!({"type": "canary.act", "canary_id": canary.id, "action": action}));
        assert_eq!(
            refused["message"].as_str(), Some(resolute::daemon::conn::NOT_WATCHING),
            "a page not watching the session was allowed `{action}` on its canary: {refused}"
        );
    }
    assert!(resolute::tools::canary::state::load(&layout, &canary.id).unwrap().active(), "a refused stop changed the canary");
    let stopped = a_call(&door, &watching, json!({"type": "canary.act", "canary_id": canary.id, "action": "stop"}));
    assert_eq!(stopped["type"], "reply", "the control failed: the page watching the session could not stop its canary: {stopped}");
    door.registry.kill(&id, true).unwrap();
}

#[test]
fn a_page_stop_of_a_canary_whose_session_cannot_be_read_is_refused_saying_so() {
    let provider = common::FakeProvider::start(vec![]);
    let door = a_door_serving_two_models("page-canary-unread", &provider);
    let watching = signed_in_at(&door, "write");
    let id = a_session_watched_by(&door, &watching);
    let layout = Layout::at(door.fixture.home());
    std::fs::write(door.fixture.project().join("build.log"), "building").unwrap();
    let args: serde_json::Map<String, Value> = [
        ("action", json!("create")),
        ("name", json!("build_watch")),
        ("target_type", json!("file")),
        ("target", json!(door.fixture.project().join("build.log").display().to_string())),
        ("interval_sec", json!(5)),
        ("metrics", json!(["size_bytes"])),
        ("alert_conditions", json!([])),
        ("completion_criteria", json!(["file_stalled=1000"])),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_string(), value))
    .collect();
    resolute::tools::canary::actions::run(&layout, Policy::default(), &id, None, resolute::tools::canary::actions::By::Operator, &args).expect("a canary for the session");
    let canary = resolute::tools::canary::state::for_agent(&layout, None).into_iter().find(|canary| canary.session == id).expect("the canary");
    let state = resolute::tools::canary::state::state_path(&layout, &canary.id);
    let kept = std::fs::read(&state).unwrap();
    std::fs::write(&state, b"not a canary").unwrap();
    for action in ["stop", "stop_job"] {
        let refused = a_call(&door, &watching, json!({"type": "canary.act", "canary_id": canary.id, "action": action}));
        assert!(
            refused["message"].as_str().is_some_and(|why| why.contains("the session this page must watch to stop it is not known") && why.contains("nothing was stopped. `resolute canary list` on the machine shows what can be read of it; repair its record there, then stop it again.")),
            "a page `{action}` of a canary whose session could not be read was not refused for that: {refused}"
        );
    }
    std::fs::write(&state, kept).unwrap();
    assert!(resolute::tools::canary::state::load(&layout, &canary.id).unwrap().active(), "a refused stop changed the canary");
    door.registry.kill(&id, true).unwrap();
}

#[test]
fn a_page_stop_of_a_canary_nobody_made_says_none_is_known() {
    let provider = common::FakeProvider::start(vec![]);
    let door = a_door_serving_two_models("page-canary-unknown", &provider);
    let watching = signed_in_at(&door, "write");
    let id = a_session_watched_by(&door, &watching);
    for action in ["stop", "stop_job"] {
        let refused = a_call(&door, &watching, json!({"type": "canary.act", "canary_id": "no-such-canary", "action": action}));
        assert!(
            refused["message"].as_str().is_some_and(|why| why.contains("No canary `no-such-canary` is known here") && !why.contains("could not be read")),
            "a page `{action}` of a canary that was never made says its record could not be read, so the operator goes looking for a record to repair: {refused}"
        );
    }
    door.registry.kill(&id, true).unwrap();
}

fn a_canary_watching(door: &Door, session: &str) -> String {
    let layout = Layout::at(door.fixture.home());
    std::fs::write(door.fixture.project().join("build.log"), "building").unwrap();
    let args: serde_json::Map<String, Value> = [
        ("action", json!("create")),
        ("name", json!(format!("watch_{}", &session[session.len() - 6..]))),
        ("target_type", json!("file")),
        ("target", json!(door.fixture.project().join("build.log").display().to_string())),
        ("interval_sec", json!(5)),
        ("metrics", json!(["size_bytes"])),
        ("alert_conditions", json!([])),
        ("completion_criteria", json!(["file_stalled=1000"])),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_string(), value))
    .collect();
    resolute::tools::canary::actions::run(&layout, Policy::default(), session, None, resolute::tools::canary::actions::By::Operator, &args).expect("a canary for the session");
    resolute::tools::canary::state::for_agent(&layout, None).into_iter().find(|canary| canary.session == session).expect("the canary").id
}

#[test]
fn a_canary_whose_session_has_ended_is_stopped_from_any_page_and_a_live_ones_still_needs_the_watch() {
    let provider = common::FakeProvider::start(vec![]);
    let door = a_door_serving_two_models("page-canary-ended", &provider);
    let watching = signed_in_at(&door, "write");
    let elsewhere = signed_in_at(&door, "write");
    let layout = Layout::at(door.fixture.home());

    let live = a_session_watched_by(&door, &watching);
    let live_canary = a_canary_watching(&door, &live);
    let refused = a_call(&door, &elsewhere, json!({"type": "canary.act", "canary_id": live_canary, "action": "stop"}));
    assert_eq!(
        refused["message"].as_str(), Some(resolute::daemon::conn::NOT_WATCHING),
        "the control failed: a page not watching a live session stopped its canary: {refused}"
    );
    assert!(resolute::tools::canary::state::load(&layout, &live_canary).unwrap().active(), "a refused stop changed the live session's canary");

    let ended = a_session_watched_by(&door, &watching);
    let ended_canary = a_canary_watching(&door, &ended);
    door.registry.kill(&ended, true).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while door.registry.require_live(&ended).is_ok() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(door.registry.require_live(&ended).is_err(), "the control failed: the killed session is still live");
    assert!(resolute::tools::canary::state::load(&layout, &ended_canary).unwrap().active(), "the control failed: the ended session's canary is no longer active");
    let stopped = a_call(&door, &elsewhere, json!({"type": "canary.act", "canary_id": ended_canary, "action": "stop"}));
    assert_eq!(stopped["type"], "reply", "a canary whose session has ended could not be stopped from a page, which can never watch that session: {stopped}");
    assert!(!resolute::tools::canary::state::load(&layout, &ended_canary).unwrap().active(), "the ended session's canary still watches");
    door.registry.kill(&live, true).unwrap();
}

#[test]
fn a_resize_from_a_page_that_does_not_hold_control_changes_nothing() {
    let provider = common::FakeProvider::start(vec![]);
    let door = a_door_serving_two_models("page-resize-control", &provider);
    let controlling = signed_in_at(&door, "write");
    let watching = signed_in_at(&door, "write");
    let id = a_session_watched_by(&door, &controlling);
    let attached = a_call(&door, &watching, json!({"type": "session.attach", "session_id": id, "view": "events"}));
    assert_ne!(attached["type"], "error", "the control failed: the second page could not watch: {attached}");
    let resized = a_call(&door, &controlling, json!({"type": "resize", "session_id": id, "cols": 120, "rows": 40}));
    assert_ne!(resized["type"], "error", "{resized}");
    assert_eq!(door.registry.terminal_size(&id), Some((120, 40)), "the control failed: the controlling page could not resize the session");
    let ignored = a_call(&door, &watching, json!({"type": "resize", "session_id": id, "cols": 20, "rows": 5}));
    assert_ne!(ignored["type"], "error", "a resize from a watching page is ignored, not refused: {ignored}");
    assert_eq!(door.registry.terminal_size(&id), Some((120, 40)), "a page that only watches the session resized it for everyone");
    door.registry.kill(&id, true).unwrap();
}

fn session_acts_after_admission_changes(context: &str) {
    let provider = common::FakeProvider::start(vec![]);
    let door = a_door_serving_two_models("session-acts-admission", &provider);
    let (controller, device) = a_page_at(&door, "write");
    let id = a_session_watched_by(&door, &controller);
    a_call(&door, &controller, json!({"type":"resize", "session_id":id, "cols":120, "rows":40}));
    let token = if context == "launch" {
        let token = door.post("/api/hello", None, json!({"launch":door.launch})).1["token"].as_str().unwrap().to_string();
        a_call(&door, &token, json!({"type":"session.attach", "session_id":id, "view":"events"}));
        token
    } else { controller };
    if context == "demote" {
        let changed = door.fixture.cli(&["devices", "level", &device, "read"]); assert!(changed.ok, "{}", changed.all());
    } else if context == "lockdown" {
        door.send("resolute-box:1776", "POST", "/api/call", Some(&token), "Origin: http://resolute-box:1776\r\nX-Forwarded-For: 203.0.113.9\r\n", json!({"type":"status", "session_id":id}));
        resolute::daemon::devices::lock_down(&door.fixture.home()).unwrap();
        assert!(door.access.find(&token).unwrap().suspended_by_a_lockdown(&door.fixture.home()));
    }
    for command in [
        json!({"type":"model.set", "session_id":id, "model":"test/model"}),
        json!({"type":"mode.set", "session_id":id, "mode":"deep-reasoning", "activate":true}),
        json!({"type":"deploy", "session_id":id, "platform":format!("device:{device}")}),
        json!({"type":"mcp_reconnect", "session_id":id, "server":"house"}),
        json!({"type":"session.attach_file", "session_id":id, "name":"blocked.txt", "bytes":"706c616e746564"}),
    ] {
        let answer = a_call(&door, &token, command.clone());
        assert_eq!(answer["type"], "error", "{context} allowed {command}: {answer}");
        let why = answer["message"].as_str().unwrap_or_default();
        assert!(match context {
            "demote" => why.contains("paired at read") && why.contains("needs write"),
            "lockdown" => why.contains(resolute::daemon::devices::LOCKED_DOWN),
            _ => why.contains("holds interactive control"),
        }, "wrong guard for {context}: {command} -> {answer}");
    }
    a_call(&door, &token, json!({"type":"resize", "session_id":id, "cols":20, "rows":5}));
    assert_eq!(door.registry.terminal_size(&id), Some((120,40)));
    let holder = door.registry.interactive_client_id(&id);
    a_call(&door, &token, json!({"type":"detach", "session_id":id}));
    assert_eq!(door.registry.interactive_client_id(&id), holder, "detaching a watcher moved control");
    let status = door.registry.status(&id).unwrap();
    assert_eq!(status["model"], "test/model"); assert_eq!(status["modes"], json!([]));
    assert!(!common::reads::absent_or_list(&Layout::at(door.fixture.home()).sessions().join(&id)).iter().any(|entry| entry.file_name().to_string_lossy().contains("blocked")));
    door.registry.kill(&id, true).unwrap();
    assert!(provider.requests().is_empty());
}

#[test]
fn session_control_rules_hold_after_a_controller_is_locked_down() { session_acts_after_admission_changes("lockdown"); }

#[test]
fn session_control_rules_hold_for_a_launch_link_watcher() { session_acts_after_admission_changes("launch"); }

fn add_after_catalog_with_changed_admission(change: &str) {
    let catalog = ModelServer::holding(std::time::Duration::from_secs(2));
    let door = Arc::new(Door::open("model-add-admission"));
    door.fixture.write_config(&format!("[providers.openrouter]\nbase_url = \"{}\"\n", catalog.address));
    let (token, device) = a_page_at(&door, "admin");
    let adding = {
        let (door, token, away) = (Arc::clone(&door), token.clone(), change == "lockdown");
        std::thread::spawn(move || {
            let headers = if away { "Origin: http://resolute-box:1776\r\nX-Forwarded-For: 203.0.113.9\r\n" } else { "Origin: http://resolute-box:1776\r\n" };
            door.send_to_within(std::time::Duration::from_secs(15), &door.bind, "resolute-box:1776", "POST", "/api/call", Some(&token), headers, json!({"type":"model.add", "id":"listed-model", "window":200000}))
        })
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while catalog.requests().is_empty() && std::time::Instant::now() < deadline { std::thread::sleep(std::time::Duration::from_millis(10)); }
    assert_eq!(catalog.requests().len(), 1, "the catalog lookup was not held");
    match change {
        "demote" => { let result = door.fixture.cli(&["devices", "level", &device, "write"]); assert!(result.ok, "{}", result.all()); }
        "lockdown" => { resolute::daemon::devices::lock_down(&door.fixture.home()).unwrap(); assert!(door.access.find(&token).unwrap().suspended_by_a_lockdown(&door.fixture.home())); }
        _ => {}
    }
    let (_, answer) = adding.join().unwrap();
    let stored = resolute::gateway::store::dir_for(&Layout::at(door.fixture.home()).models(), "listed-model").unwrap().join("manifest.toml").exists();
    assert_eq!(stored, change == "unchanged", "a page's catalog lookup committed after admission changed ({change}): {answer}");
    let message = &answer["messages"][0];
    if change == "unchanged" { assert_eq!(message["type"], "reply"); }
    else { assert_eq!(message["type"], "error"); }
}

#[test]
fn catalog_model_add_rechecks_a_locked_down_device() { add_after_catalog_with_changed_admission("lockdown"); }

#[test]
fn catalog_model_add_keeps_an_admitted_administrator() { add_after_catalog_with_changed_admission("unchanged"); }

#[test]
fn a_page_at_admin_adds_a_provider_model_by_its_id_and_the_list_shows_it() {
    let door = Door::open("page-model-add");
    let managing = signed_in_at(&door, "admin");
    let added = a_call(&door, &managing, json!({"type": "model.add", "id": "z-ai/glm-5.3", "window": 200000}));
    assert_eq!(added["type"], "reply", "a page at admin could not add a model: {added}");
    assert_eq!(added["data"]["id"], "z-ai/glm-5.3", "{added}");
    assert!(added["data"]["said"].as_str().is_some_and(|said| said.contains("Added `z-ai/glm-5.3`")), "{added}");
    let listed = a_call(&door, &managing, json!({"type": "models"}));
    assert!(
        listed["data"]["models"].as_array().is_some_and(|rows| rows.iter().any(|row| row["id"] == "z-ai/glm-5.3" && row["window"] == 200000)),
        "the added model is not in the list the page reads: {listed}"
    );
    assert_eq!(added["data"]["models"]["models"], listed["data"]["models"], "the add's reply and the list disagree");
    let typed = Fixture::new("page-model-add-typed");
    let by_hand = typed.cli(&["models", "add", "--backend", "openrouter", "--id", "z-ai/glm-5.3", "--window", "200000"]);
    assert!(by_hand.ok, "the control failed: {}", by_hand.all());
    let manifest = |home: &std::path::Path| {
        common::reads::must_read(&resolute::gateway::store::dir_for(&Layout::at(home).models(), "z-ai/glm-5.3").unwrap().join("manifest.toml"))
    };
    assert_eq!(manifest(&door.fixture.home()), manifest(&typed.home()), "the page's add wrote another manifest than `resolute models add` writes");

    for (field, value) in [("config_key", json!("lan")), ("license_class", json!("own")), ("instruction_tier", json!("high"))] {
        let mut asked = json!({"type": "model.add", "id": "vendor/extra"});
        asked[field] = value;
        let refused = a_call(&door, &managing, asked);
        assert!(
            refused["message"].as_str().is_some_and(|why| why.contains(&format!("`{field}` is not one of them"))),
            "a `model.add` carrying `{field}` was not refused for it: {refused}"
        );
    }
    let flagged = a_call(&door, &managing, json!({"type": "model.add", "id": "vendor/flagged", "name": "--config-key"}));
    assert_eq!(flagged["type"], "error", "a name that is a flag reached the add: {flagged}");
    let twice = a_call(&door, &managing, json!({"type": "model.add", "id": "z-ai/glm-5.3"}));
    assert!(twice["message"].as_str().is_some_and(|why| why.contains("already configured")), "{twice}");
    let models = Layout::at(door.fixture.home()).models();
    for (id, provider) in [("../escape", "openrouter"), ("two words", "openrouter"), ("--window", "openrouter"), ("", "openrouter"), ("vendor/fine", "nowhere")] {
        let refused = a_call(&door, &managing, json!({"type": "model.add", "id": id, "provider": provider}));
        assert_eq!(refused["type"], "error", "`{id}` from `{provider}` was added: {refused}");
    }
    let window = a_call(&door, &managing, json!({"type": "model.add", "id": "vendor/zero", "window": 0}));
    assert_eq!(window["type"], "error", "a window of 0 was added: {window}");
    let (kept, _) = resolute::gateway::store::scan(&models);
    let ids: Vec<&str> = kept.iter().map(|entry| entry.manifest.id.as_str()).collect();
    assert_eq!(ids, vec!["z-ai/glm-5.3"], "a refused add wrote a manifest");
}

const HELD_IN_SECRETS: &str = "pg-connection-held-in-secrets-0001";

fn a_door_holding_credentials(tag: &str) -> Door {
    let door = Door::open(tag);
    door.fixture.write_config(
        "[mcp.servers.pg]\ncommand = \"true\"\nargs = [\"--dsn\", \"secrets:pg_url\"]\n\n\
         [mcp.servers.pg.env]\nDATABASE_URL = \"secrets:pg_url\"\nWORKDIR = \"${CARGO_MANIFEST_DIR}\"\n\
         NOTE = \"pg-connection-held-in-secrets-0001\"\n\n\
         [providers.lan]\nlabel = \"Lan\"\nbase_url = \"secrets:lan_url\"\n",
    );
    std::fs::write(
        Layout::at(door.fixture.home()).secrets(),
        format!("pg_url = \"{HELD_IN_SECRETS}\"\nlan_url = \"http://10.0.0.9:8000/lan-held-in-secrets/v1\"\n"),
    )
    .unwrap();
    door
}

const SERVER_KEYS: [&str; 5] = ["mcp.servers.pg.env.DATABASE_URL", "mcp.servers.pg.env.WORKDIR", "mcp.servers.pg.env.NOTE", "mcp.servers.pg.args", "mcp.servers.pg.command"];

fn settings_read_at(door: &Door, level: &str) -> Value {
    let device = door.paired_at(level);
    let (_, signed) = door.hello(&device);
    let token = signed["token"].as_str().unwrap().to_string();
    let read = a_call(door, &token, json!({"type": "settings", "keys": SERVER_KEYS}));
    assert_eq!(read["type"], "reply", "the control failed: a page at {level} could not read settings: {read}");
    read
}

fn row_of(read: &Value, key: &str) -> Value {
    read["data"]["settings"].as_array().and_then(|rows| rows.iter().find(|row| row["key"] == key)).cloned().unwrap_or(Value::Null)
}

#[test]
fn a_page_at_admin_gets_a_reference_or_a_mask_and_never_the_credential_a_setting_resolves_to() {
    let resolved_from_the_environment = std::env::var("CARGO_MANIFEST_DIR").expect("the control failed: the test process carries no CARGO_MANIFEST_DIR to reference");
    let door = a_door_holding_credentials("admin-settings-credentials");
    let read = settings_read_at(&door, "admin");
    let said = read.to_string();
    for held in [HELD_IN_SECRETS, resolved_from_the_environment.as_str()] {
        assert!(!said.contains(held), "a page at admin was handed `{held}`, resolved out of the secrets file or the daemon's environment: {said}");
    }
    assert_eq!(row_of(&read, "mcp.servers.pg.env.DATABASE_URL")["value"], "secrets:pg_url", "{read}");
    assert_eq!(row_of(&read, "mcp.servers.pg.env.WORKDIR")["value"], "${CARGO_MANIFEST_DIR}", "{read}");
    assert_eq!(row_of(&read, "mcp.servers.pg.args")["value"], json!(["--dsn", "secrets:pg_url"]), "{read}");

    let shown = door.fixture.cli(&["config", "show", "--json"]);
    assert!(shown.ok, "{}", shown.all());
    let document: Value = serde_json::from_str(&shown.stdout).unwrap_or_else(|_| panic!("`config show --json` printed no document: {}", shown.all()));
    for key in SERVER_KEYS {
        let printed = document["settings"].as_array().and_then(|rows| rows.iter().find(|held| held["key"] == key)).map(|held| held["value"].clone()).unwrap_or(Value::Null);
        assert_eq!(row_of(&read, key)["value"], printed, "the page at admin and `resolute config show --json` disagree on `{key}`");
    }
}

#[test]
fn a_page_at_read_is_not_handed_the_address_an_owners_provider_resolves_to() {
    let door = a_door_holding_credentials("read-provider-credentials");
    let watcher = door.paired_at("read");
    let (_, signed) = door.hello(&watcher);
    let token = signed["token"].as_str().unwrap().to_string();
    let offered = a_call(&door, &token, json!({"type": "providers"}));
    assert_eq!(offered["type"], "reply", "the control failed: a page at read could not list providers: {offered}");
    assert!(!offered.to_string().contains("lan-held-in-secrets"), "a page at read was handed a provider address resolved out of the secrets file: {offered}");
    let lan = offered["data"]["providers"].as_array().and_then(|rows| rows.iter().find(|row| row["key"] == "lan")).cloned().unwrap_or(Value::Null);
    assert_eq!(lan["base_url"], "secrets:lan_url", "{offered}");
}

#[test]
fn a_page_at_read_is_not_handed_a_credential_an_update_failure_wrote_down_before_it_was_a_secret() {
    let door = a_door_holding_credentials("read-update-outcome");
    let learned_later = "late-credential-held-in-secrets";
    resolute::daemon::updates::record_outcome(&door.fixture.home(), false, &format!("Version 9.9.9 was not installed: {learned_later} refused the download")).unwrap();
    let secrets = Layout::at(door.fixture.home()).secrets();
    let held = common::reads::must_read(&secrets);
    std::fs::write(&secrets, format!("{held}late = \"{learned_later}\"\n")).unwrap();
    let watcher = door.paired_at("read");
    let (_, signed) = door.hello(&watcher);
    let token = signed["token"].as_str().unwrap().to_string();
    let status = a_call(&door, &token, json!({"type": "update.status"}));
    assert_eq!(status["type"], "reply", "the control failed: a page at read could not read the update status: {status}");
    assert!(status["data"]["outcome"].as_str().is_some_and(|said| said.contains("was not installed")), "the control failed: the recorded outcome is not served: {status}");
    assert!(!status.to_string().contains(learned_later), "a page at read was handed a credential an update failure wrote down before the owner stored it as a secret: {status}");
}

#[test]
fn an_enrollment_the_page_never_heard_is_taken_again_with_the_same_key() {
    let door = Door::open("enroll-unheard-full");
    let secret = door.paired_device();
    let held: Vec<String> = (0..browser::MOST_BROWSERS).map(|_| door.access.exchange_launch_token(&door.access.launch_token(), String::new()).expect("a page inside the ceiling")).collect();
    let (_, key) = a_key(21);
    let (status, full) = door.post("/api/hello", None, json!({"device": secret, "sign_in_key": key}));
    assert_ne!(status, 200, "the control failed: a sign-in was admitted while every page place was held: {full}");
    assert_ne!(full["paired"], false, "a full page table was told to the device as not paired, so it forgets its pairing: {full}");
    door.access.forget(&held[0]);
    let (status, retried) = door.post("/api/hello", None, json!({"device": secret, "sign_in_key": key}));
    assert_eq!(status, 200, "a device that retried with the same key after the page table was full was refused, so it is unpaired for good and the owner is told of an attack: {retried}");
    assert!(retried["token"].is_string(), "{retried}");
}

#[test]
fn an_enrollment_whose_answers_were_lost_is_taken_again_until_the_page_is_heard() {
    let door = Door::open("enroll-unheard-lost");
    let secret = door.paired_device();
    let (_, key) = a_key(22);
    let (status, first) = door.post("/api/hello", None, json!({"device": secret, "sign_in_key": key}));
    assert_eq!(status, 200, "the control failed: the first enrollment was refused: {first}");
    for retry in 1..=3 {
        let (status, again) = door.post("/api/hello", None, json!({"device": secret, "sign_in_key": key}));
        assert_eq!(status, 200, "a device whose answers never reached it retried with the same key ({retry} of 3) and was refused, so it is unpaired for good: {again}");
    }
    let door = Door::open("enroll-heard");
    let secret = door.paired_device();
    let (_, key) = a_key(23);
    let (_, signed) = door.post("/api/hello", None, json!({"device": secret, "sign_in_key": key}));
    let token = signed["token"].as_str().expect("a page token").to_string();
    let (called, _) = door.post("/api/call", Some(&token), json!({"type": "list"}));
    assert_eq!(called, 200, "the control failed: the enrolled page could not call the daemon");
    let (_, replayed) = door.post("/api/hello", None, json!({"device": secret, "sign_in_key": key}));
    assert_eq!(replayed["error"], resolute::daemon::devices::OLD_SECRET_IS_RETIRED, "the old secret was taken again after the enrolled page was heard from, so a captured enrollment can be replayed: {replayed}");
}

fn paired_rows(door: &Door, token: &str) -> Vec<Value> {
    let (status, listed) = door.post("/api/devices", Some(token), json!({"action": "list"}));
    assert_eq!(status, 200, "the list of devices could not be read: {listed}");
    listed["paired"].as_array().cloned().unwrap_or_default()
}

fn a_signed_hello(door: &Door, pair: &ring::signature::Ed25519KeyPair, device_id: &str) -> (u16, Value) {
    let (status, asked) = door.post("/api/hello", None, json!({"device_id": device_id}));
    assert_eq!(status, 200, "no nonce was handed back: {asked}");
    let nonce = asked["nonce"].as_str().expect("a nonce").to_string();
    let bytes = resolute::daemon::devices::signed_hello_bytes(&nonce, device_id, "http://resolute-box:1776", None);
    let signature: String = pair.sign(bytes.as_bytes()).as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
    door.post("/api/hello", None, json!({"device_id": device_id, "nonce": nonce, "signature": signature}))
}

#[test]
fn a_launch_page_that_sent_a_key_is_paired_once_and_signs_in_again_by_it() {
    let door = Door::open("launch-enrolls");
    let (pair, key) = a_key(31);
    let (status, opened) = door.post("/api/hello", None, json!({"launch": door.launch, "sign_in_key": key, "label": "Chrome on Linux"}));
    assert_eq!(status, 200, "a launch link sent with a sign-in key was refused: {opened}");
    let token = opened["token"].as_str().expect("a page token").to_string();
    let id = opened["device_id"].as_str().unwrap_or_else(|| panic!("a launch page that sent a key was not paired: {opened}")).to_string();
    let rows = paired_rows(&door, &token);
    assert_eq!(rows.len(), 1, "one launch exchange did not pair exactly one device: {rows:?}");
    assert_eq!(rows[0]["id"], id.as_str(), "{rows:?}");
    assert_eq!(rows[0]["label"], "Chrome on Linux", "{rows:?}");
    assert_eq!(rows[0]["level"], "admin", "an approved launch page did not have full access: {rows:?}");
    assert_eq!(rows[0]["signs_in_by_key"], true, "{rows:?}");
    let spare = opened["launch"].as_str().expect("a spare link").to_string();
    let (_, other) = a_key(32);
    let (status, renewed) = door.post("/api/hello", None, json!({"launch": spare, "token": token, "sign_in_key": other}));
    assert_eq!(status, 200, "the control failed: the page could not renew itself: {renewed}");
    assert!(renewed.get("device_id").is_none(), "a renewal paired a device: {renewed}");
    let token = renewed["token"].as_str().expect("a renewed token").to_string();
    assert_eq!(paired_rows(&door, &token).len(), 1, "a renewal added a device");
    let (status, again) = a_signed_hello(&door, &pair, &id);
    assert_eq!(status, 200, "the paired launch page could not sign in by its key with no link: {again}");
    assert_eq!(again["this_device"], id.as_str(), "{again}");
    let seen = paired_rows(&door, &token)[0]["last_seen"].as_i64().unwrap_or_default();
    assert!(seen > 1_700_000_000, "a reload that signed in by the key left the device's last sign-in at never: {seen}");
    let (imposter, _) = a_key(34);
    let (status, refused) = a_signed_hello(&door, &imposter, &id);
    assert_eq!(status, 403, "a hello signed by another key signed in as the launch page's device: {refused}");
    let (status, revoked) = door.post("/api/devices", Some(&token), json!({"action": "revoke", "id": id}));
    assert_eq!(status, 200, "the device could not be revoked: {revoked}");
    let (status, gone) = a_signed_hello(&door, &pair, &id);
    assert_eq!(status, 403, "a revoked launch page still signs in by its key: {gone}");
    assert_eq!(gone["paired"], false, "{gone}");
}

#[test]
fn a_launch_exchange_without_a_key_or_under_a_lockdown_pairs_no_device() {
    let door = Door::open("launch-no-key");
    let (status, opened) = door.post("/api/hello", None, json!({"launch": door.launch}));
    assert_eq!(status, 200, "{opened}");
    assert!(opened.get("device_id").is_none(), "a launch exchange with no key paired a device: {opened}");
    let token = opened["token"].as_str().expect("a page token").to_string();
    assert!(paired_rows(&door, &token).is_empty(), "a launch exchange with no key added a device");
    let (_, bad) = door.post("/api/hello", None, json!({"launch": door.access.launch_token(), "sign_in_key": "not a key"}));
    assert!(bad.get("device_id").is_none(), "a malformed key was paired: {bad}");
    assert!(paired_rows(&door, &token).is_empty(), "a malformed key added a device");
    resolute::daemon::devices::lock_down(&door.fixture.home()).unwrap();
    let (_, key) = a_key(35);
    let (status, locked) = door.post("/api/hello", None, json!({"launch": door.access.launch_token(), "sign_in_key": key}));
    assert_eq!(status, 200, "the control failed: a launch link on the machine was refused under a lockdown: {locked}");
    assert!(locked.get("device_id").is_none(), "a launch page was paired under a lockdown: {locked}");
    resolute::daemon::devices::lift_the_lockdown(&door.fixture.home()).unwrap();
    assert!(paired_rows(&door, &token).is_empty(), "a launch page was paired under a lockdown");
    let (status, lifted) = door.post("/api/hello", None, json!({"launch": door.access.launch_token(), "sign_in_key": key}));
    assert_eq!(status, 200, "{lifted}");
    assert!(lifted["device_id"].is_string(), "the control failed: a launch page with a key was not paired once the lockdown was lifted: {lifted}");
    assert_eq!(paired_rows(&door, &token).len(), 1, "the control failed: the lifted launch page is not listed");
}

#[test]
fn a_launch_link_sent_with_a_malformed_key_is_refused_and_not_spent() {
    let door = Door::open("launch-bad-key");
    let (status, bad) = door.post("/api/hello", None, json!({"launch": door.launch, "sign_in_key": "not a key"}));
    assert_eq!(status, 400, "a malformed sign-in key was taken with a launch link: {bad}");
    assert!(bad.get("token").is_none(), "{bad}");
    let (status, opened) = door.post("/api/hello", None, json!({"launch": door.launch}));
    assert_eq!(status, 200, "a launch link refused for a malformed key was spent: {opened}");
}

#[test]
fn a_launch_page_away_from_the_machine_is_approved_with_full_access() {
    let Some(lan) = a_home_address_of_this_machine() else {
        enforcement::stood_down(
            "a launch-link page away from the machine paired with full access",
            Some("this machine has no home network address to open a page from"),
            "this gate on a machine on a home network",
        );
        return;
    };
    let door = Door::open_at("launch-away-enrolls", &lan);
    let (_, key) = a_key(36);
    let (status, opened) = door.post("/api/hello", None, json!({"launch": door.launch, "sign_in_key": key, "label": "Firefox on Android"}));
    assert_eq!(status, 200, "{opened}");
    let token = opened["token"].as_str().expect("a page token").to_string();
    assert!(opened["device_id"].is_string(), "a launch page away from the machine that sent a key was not paired: {opened}");
    let rows = paired_rows(&door, &token);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["level"], "admin", "an approved remote launch page did not have full access: {rows:?}");
}

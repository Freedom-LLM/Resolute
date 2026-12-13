mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;

use common::Fixture;
use resolute::daemon::{browser, credentials, dashboard, devices};
use resolute::storage::{Layout, perms::Policy};
use serde_json::{Value, json};

const PASSWORD: &str = "correct horse battery";

struct Door {
    fixture: Fixture,
    server: dashboard::Server,
    launch: String,
    access: Arc<browser::Access>,
}

impl Door {
    fn open(tag: &str) -> Self {
        let fixture = Fixture::new(tag);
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
        let access = Arc::new(browser::Access::new(launch.clone(), browser::UNREACHED_GRACE));
        let surface = Arc::new(browser::Surface { registry, mcp, stores, policy: Policy::default(), access: Arc::clone(&access) });
        let log = Arc::new(resolute::daemon::log::DaemonLog::open(&layout.daemon_log(), false).unwrap());
        let server = dashboard::serve_where(&dashboard::Reachable::at("127.0.0.1", "resolute-box"), Some(0), log, Some(surface)).unwrap();
        credentials::set_the_password(&fixture.home(), PASSWORD).unwrap();
        Self { fixture, server, launch, access }
    }

    fn post(&self, path: &str, token: Option<&str>, body: Value) -> (u16, Value) {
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
        let status = reply.split_whitespace().nth(1).and_then(|code| code.parse().ok()).unwrap_or(0);
        let json = reply.split_once("\r\n\r\n").and_then(|(_, body)| serde_json::from_str(body).ok()).unwrap_or(Value::Null);
        (status, json)
    }

    fn a_page(&self, launch: &str) -> String {
        self.a_page_and_its_spare(launch, None).0
    }

    fn a_page_and_its_spare(&self, launch: &str, previous: Option<&str>) -> (String, String) {
        let mut proof = json!({"launch": launch});
        if let Some(token) = previous { proof["token"] = json!(token); }
        let (status, hello) = self.post("/api/hello", None, proof);
        assert_eq!(status, 200, "a page opened from a link was not let in: {hello}");
        let token = hello["token"].as_str().expect("no token for the page").to_string();
        let spare = hello["launch"].as_str().expect("no spare link for the page").to_string();
        (token, spare)
    }

    fn a_device_at_read(&self) -> String {
        let secret = self.a_device_secret_at_read();
        self.sign_in(&secret)
    }

    fn sign_in(&self, secret: &str) -> String {
        let (status, signed) = self.post("/api/hello", None, json!({"device": secret}));
        assert_eq!(status, 200, "the paired device was not let in: {signed}");
        signed["token"].as_str().expect("no token for the device").to_string()
    }

    fn a_device_secret_at_read(&self) -> String {
        let (_, asked) = self.post("/api/pair", None, json!({"label": "Tablet"}));
        let pairing = asked["pairing"].as_str().expect("no pairing was handed back").to_string();
        let code = asked["code"].as_str().expect("no code was shown").to_string();
        let approved = self.fixture.cli(&["devices", "approve", &code]);
        assert!(approved.ok, "the device was not paired at read:\n{}", approved.all());
        let (_, after) = self.post("/api/pair/wait", None, json!({"pairing": pairing}));
        after["device"].as_str().unwrap_or_else(|| panic!("the paired device got no secret: {after}")).to_string()
    }

    fn guess(&self, token: &str, action: &str, password: &str) -> (u16, Value) {
        self.post("/api/devices", Some(token), json!({"action": action, "id": "nobody", "password": password}))
    }
}

#[test]
fn three_device_password_failures_hold_that_device_and_not_the_owners_page_lift() {
    let door = Door::open("one-place-device");
    let page = door.a_page(&door.launch);
    let device = door.a_device_at_read();
    assert_eq!(door.guess(&page, "unlock", PASSWORD).0, 200);
    let (status, said) = door.post("/api/devices", Some(&page), json!({"action": "lockdown"}));
    assert_eq!(status, 200, "the control: the owner's page could not lock down: {said}");
    for _ in 0..3 {
        let (status, said) = door.guess(&device, "unlock", "wrong horse battery");
        assert_ne!(status, 200, "a wrong password cleared a device: {said}");
    }
    let (status, said) = door.guess(&device, "unlock", PASSWORD);
    assert!(status != 200 && said.to_string().contains("Sign-in is locked"), "the control: the guessing device was not held: {status} {said}");
    let (status, said) = door.post("/api/devices", Some(&page), json!({"action": "lift", "password": PASSWORD}));
    assert_eq!(status, 200, "a guessing device's hold kept the owner's own page from lifting lockdown: {said}");
    assert!(!devices::locked_down(&door.fixture.home()), "the owner's lift with the right password left the lockdown on");
}

#[test]
fn a_page_from_another_launch_link_is_not_held_by_a_guessing_page() {
    let door = Door::open("one-place-pages");
    let guessing = door.a_page(&door.launch);
    let owners = door.a_page(&door.access.launch_token());
    for _ in 0..3 {
        let (status, said) = door.guess(&guessing, "unlock", "wrong horse battery");
        assert_ne!(status, 200, "a wrong password unlocked a page: {said}");
    }
    let (status, held) = door.guess(&guessing, "unlock", PASSWORD);
    assert!(status != 200 && held.to_string().contains("Sign-in is locked"), "the control: the guessing page was not held: {status} {held}");
    let (status, said) = door.guess(&owners, "unlock", PASSWORD);
    assert_eq!(status, 200, "a page guessing from one launch link held the owner's page from another: {said}");
    assert!(held.to_string().contains(&resolute::daemon::credentials::reset_command()), "the held page was not told where the way past the hold is: {held}");
}

#[test]
fn a_page_opened_from_a_held_pages_spare_link_is_still_held() {
    let door = Door::open("one-place-spare");
    let (guessing, spare) = door.a_page_and_its_spare(&door.launch, None);
    for _ in 0..3 {
        let (status, said) = door.guess(&guessing, "unlock", "wrong horse battery");
        assert_ne!(status, 200, "a wrong password unlocked a page: {said}");
    }
    let (renewed, next) = door.a_page_and_its_spare(&spare, Some(&guessing));
    let (status, said) = door.guess(&renewed, "unlock", PASSWORD);
    assert_ne!(status, 200, "a page opened from a held page's spare link got a fresh count of guesses: {said}");
    assert!(said.to_string().contains("Sign-in is locked"), "{said}");
    let (again, _) = door.a_page_and_its_spare(&next, Some(&renewed));
    let (status, said) = door.guess(&again, "unlock", PASSWORD);
    assert_ne!(status, 200, "a spare of a spare got a fresh count of guesses: {said}");
    assert!(said.to_string().contains("Sign-in is locked"), "a twice-renewed page was refused for something other than its password hold: {said}");
}

#[test]
fn a_held_device_signing_in_again_is_still_held() {
    let door = Door::open("one-place-again");
    let secret = door.a_device_secret_at_read();
    let first = door.sign_in(&secret);
    for _ in 0..3 {
        door.guess(&first, "unlock", "wrong horse battery");
    }
    let again = door.sign_in(&secret);
    let (status, said) = door.guess(&again, "unlock", PASSWORD);
    assert!(status != 200 && said.to_string().contains("Sign-in is locked"), "signing in again gave a held device a fresh count: {status} {said}");
}

#[test]
fn the_manual_has_the_procedure_the_refusal_names() {
    let manual = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/manual.md")).unwrap();
    let door=Door::open("held-password-procedure");
    let page=door.a_page(&door.launch);
    for _ in 0..3 { assert_ne!(door.guess(&page,"unlock","wrong horse battery").0,200); }
    let (_,reply)=door.guess(&page,"unlock",PASSWORD);
    assert!(reply.to_string().contains(&resolute::daemon::credentials::reset_command()),"{reply}");
    assert!(manual.contains("sudo resolute setup credentials"));
    assert!(manual.lines().any(|line| line == "### When the user password is held"), "the manual has no section the refusal names");
}

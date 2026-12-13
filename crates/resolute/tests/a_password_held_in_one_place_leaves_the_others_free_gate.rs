mod common;

use common::Fixture;
use resolute::daemon::credentials;
use resolute::daemon::protocol::{ClientMessage, ServerMessage};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::time::Duration;

const PASSWORD: &str = "correct horse battery";
const WRONG: &str = "wrong horse battery";

struct Places {
    f: Fixture,
    _daemon: common::processes::Owned,
    address: String,
    page: String,
    device: String,
}

fn held(said: &str) -> bool {
    said.contains("Five wrong user passwords") || said.contains("Sign-in is locked")
}

fn unlocked(said: &str) -> bool {
    said.contains("\"unlocked\":true")
}

fn accepted(said: &str) -> bool {
    said.starts_with("accepted: ")
}

fn this_machine_is_free(places: &Places) -> bool {
    credentials::check_sign_in_password(&places.f.home(), PASSWORD, "this machine").is_ok()
}

fn refused_for_the_password(said: &str) -> bool {
    held(said) || said.contains("That is not the user password")
}

impl Places {
    fn open(tag: &str) -> Places {
        let f = Fixture::new(tag);
        f.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n[daemon]\nshutdown_grace_secs = 1\n");
        credentials::set_the_password(&f.home(), PASSWORD).unwrap();
        let daemon = f.start_daemon();
        let dashboard = Self::over_the_socket_of(&f, ClientMessage::Dashboard).unwrap();
        let (url, launch) = dashboard["url"].as_str().unwrap().split_once("#t=").unwrap();
        let address = url.strip_prefix("http://").unwrap().trim_end_matches('/').to_string();
        let mut places = Places { f, _daemon: daemon, address, page: String::new(), device: String::new() };
        let hello = places.post("/api/hello", "", json!({"launch": launch}));
        places.page = hello["token"].as_str().unwrap_or_else(|| panic!("the page was not let in: {hello}")).to_string();
        let (pairing, code) = resolute::daemon::devices::ask_to_pair(&places.f.home(), "Tablet", "10.0.0.9").unwrap();
        let approved = places.f.cli(&["devices", "approve", &code]);
        assert!(approved.ok, "the device was not paired:\n{}", approved.all());
        let after = places.post("/api/pair/wait", "", json!({"pairing": pairing}));
        let secret = after["device"].as_str().unwrap_or_else(|| panic!("no device secret: {after}")).to_string();
        let signed = places.post("/api/hello", "", json!({"device": secret}));
        places.device = signed["token"].as_str().unwrap_or_else(|| panic!("the device was not let in: {signed}")).to_string();
        places
    }

    fn over_the_socket_of(f: &Fixture, message: ClientMessage) -> Result<Value, String> {
        let client = resolute::cli::client::Client::connect(&f.home().join("resolute.sock")).unwrap();
        client
            .request(&message, |frame| match frame {
                ServerMessage::Reply { data } => Some(Ok(data.clone())),
                ServerMessage::Error { message } => Some(Err(message.clone())),
                _ => None,
            })
            .map_err(|err| err.to_string())
    }

    fn post(&self, route: &str, token: &str, request: Value) -> Value {
        let body = request.to_string();
        let mut wire = std::net::TcpStream::connect(&self.address).unwrap();
        wire.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let carried = if token.is_empty() { String::new() } else { format!("X-Resolute-Token: {token}\r\n") };
        write!(
            wire,
            "POST {route} HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\n{carried}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len(),
            address = self.address,
        )
        .unwrap();
        let mut answer = String::new();
        wire.read_to_string(&mut answer).unwrap();
        let (_, body) = answer.split_once("\r\n\r\n").unwrap();
        serde_json::from_str(body).unwrap_or(Value::Null)
    }

    fn at_the_page(&self, password: &str) -> String {
        self.post("/api/devices", &self.page, json!({"action": "unlock", "password": password})).to_string()
    }

    fn at_the_device(&self, password: &str) -> String {
        self.post("/api/devices", &self.device, json!({"action": "unlock", "password": password})).to_string()
    }

    fn on_the_control_socket(&self, password: &str) -> String {
        let configured = Self::over_the_socket_of(
            &self.f,
            ClientMessage::BackupConfigure {
                enabled: false,
                time: "03:00".into(),
                days: Vec::new(),
                keep: 7,
                folder: self.f.root.join("copies").display().to_string(),
                max_size: 0,
                password: password.into(),
            },
        );
        match configured {
            Ok(data) => format!("accepted: {data}"),
            Err(message) => message,
        }
    }

    fn on_this_machine(&self, password: &str) -> String {
        self.f.cli_stdin(&["devices", "lift"], &format!("{password}\n")).all()
    }
}

fn hold(place: &str, typed: &dyn Fn(&str) -> String) -> String {
    for _ in 0..3 {
        let said = typed(WRONG);
        assert!(refused_for_the_password(&said), "the control failed: a wrong password at {place} was not refused for the password: {said}");
    }
    let said = typed(PASSWORD);
    assert!(held(&said), "the control failed: {place} was not held after three wrong passwords: {said}");
    said
}

#[test]
fn browser_password_failures_hold_only_that_page() {
    let places = Places::open("held-page");
    for _ in 0..3 { places.at_the_page(WRONG); }
    assert!(held(&places.at_the_page(PASSWORD)), "the control failed: three wrong passwords did not hold the page that typed them");
    let socket = places.on_the_control_socket(PASSWORD);
    assert!(accepted(&socket), "a page's wrong passwords held the control socket: {socket}");
    let machine = places.on_this_machine(PASSWORD);
    assert!(!refused_for_the_password(&machine) && this_machine_is_free(&places), "a page's wrong passwords held a terminal on this machine: {machine}");
    let device = places.at_the_device(PASSWORD);
    assert!(unlocked(&device), "a page's wrong passwords held the owner's paired device: {device}");
}

#[test]
fn wrong_passwords_on_the_control_socket_hold_this_machine_and_not_the_pages() {
    let places = Places::open("held-socket");
    hold("the control socket", &|typed| places.on_the_control_socket(typed));
    let machine = places.on_this_machine(PASSWORD);
    assert!(held(&machine), "the control socket and a terminal on this machine did not share their hold: {machine}");
    let page = places.at_the_page(PASSWORD);
    assert!(unlocked(&page), "the control socket's wrong passwords held the owner's page: {page}");
    let device = places.at_the_device(PASSWORD);
    assert!(unlocked(&device), "the control socket's wrong passwords held a paired device: {device}");
}

#[test]
fn wrong_passwords_typed_on_this_machine_hold_this_machine_and_not_the_pages() {
    let places = Places::open("held-machine");
    hold("this machine", &|typed| places.on_this_machine(typed));
    let socket = places.on_the_control_socket(PASSWORD);
    assert!(held(&socket), "a terminal on this machine and the control socket did not share their hold: {socket}");
    let page = places.at_the_page(PASSWORD);
    assert!(unlocked(&page), "wrong passwords typed on this machine held the owner's page: {page}");
}

#[test]
fn device_password_failures_hold_only_that_device() {
    let places = Places::open("held-device");
    for _ in 0..3 { places.at_the_device(WRONG); }
    assert!(held(&places.at_the_device(PASSWORD)), "the control failed: three wrong passwords did not hold the device that typed them");
    let socket = places.on_the_control_socket(PASSWORD);
    assert!(accepted(&socket), "a device's wrong passwords held the control socket: {socket}");
    let machine = places.on_this_machine(PASSWORD);
    assert!(!refused_for_the_password(&machine) && this_machine_is_free(&places), "a device's wrong passwords held a terminal on this machine: {machine}");
    let page = places.at_the_page(PASSWORD);
    assert!(unlocked(&page), "a device's wrong passwords held the owner's page: {page}");
}

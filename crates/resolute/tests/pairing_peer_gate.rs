mod common;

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
    surface: Arc<browser::Surface>,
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
        let surface = Arc::new(browser::Surface {
            registry,
            mcp,
            stores,
            policy: Policy::default(),
            access: Arc::new(browser::Access::new(browser::mint().unwrap(), browser::UNREACHED_GRACE)),
        });
        let log = Arc::new(resolute::daemon::log::DaemonLog::open(&layout.daemon_log(), false).unwrap());
        let server = dashboard::serve_where(&dashboard::Reachable::at("127.0.0.1", "resolute-box"), Some(0), log, Some(surface.clone())).unwrap();
        Self { fixture, server, surface }
    }

    fn post(&self, path: &str, token: Option<&str>, body: Value) -> (u16, Value) {
        self.post_as("resolute-box:1776", path, token, body)
    }

    fn post_as(&self, host: &str, path: &str, token: Option<&str>, body: Value) -> (u16, Value) {
        let body = body.to_string();
        let mut wire = TcpStream::connect(("127.0.0.1", self.server.port)).unwrap();
        wire.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        let carried = token.map(|token| format!("X-Resolute-Token: {token}\r\n")).unwrap_or_default();
        write!(
            wire,
            "POST {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n{carried}Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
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
            let (status, reply) = self.post("/api/devices", Some(token), json!({"action":"unlock","password":"correct horse battery"}));
            assert_eq!(status,200,"fixture unlock: {reply}");
        }
        (status, json)
    }

    fn hello(&self, device: &str) -> (u16, Value) {
        self.post("/api/hello", None, json!({"device": device}))
    }

    fn paired_device(&self) -> String {
        let (_, asked) = self.post("/api/pair", None, json!({"label": "Tablet"}));
        let pairing = asked["pairing"].as_str().expect("no pairing was handed back").to_string();
        let code = asked["code"].as_str().expect("no code was shown").to_string();
        let (_, before) = self.post("/api/pair/wait", None, json!({"pairing": pairing}));
        assert_eq!(before["approved"], false, "a pairing nobody approved was approved: {before}");
        if !resolute::daemon::credentials::is_set(&self.fixture.home()) {
            resolute::daemon::credentials::set_the_password(&self.fixture.home(), "correct horse battery").unwrap();
        }
        let approved = self.fixture.cli_stdin(&["devices", "approve", &code], "correct horse battery\n");
        assert!(approved.ok, "the code the device showed was not approved:\n{}", approved.all());
        let (_, after) = self.post("/api/pair/wait", None, json!({"pairing": pairing}));
        assert_eq!(after["approved"], true, "{after}");
        after["device"].as_str().unwrap_or_else(|| panic!("the approved device got no secret: {after}")).to_string()
    }
}

#[test]
fn a_revoked_device_closes_its_already_open_stream() {
    use std::io::{BufRead,BufReader};
    let door=Door::open("revoked-stream");let secret=door.paired_device();let (_,signed)=door.hello(&secret);let token=signed["token"].as_str().unwrap();
    let mut wire=TcpStream::connect(("127.0.0.1",door.server.port)).unwrap();wire.set_read_timeout(Some(std::time::Duration::from_secs(4))).unwrap();
    write!(wire,"GET /api/stream HTTP/1.1\r\nHost: resolute-box:1776\r\nOrigin: http://resolute-box:1776\r\nX-Resolute-Token: {token}\r\n\r\n").unwrap();
    let mut read=BufReader::new(wire);loop {let mut line=String::new();assert!(read.read_line(&mut line).unwrap()>0);if line=="\r\n" {break;}}
    let id=resolute::daemon::devices::signs_in(&door.fixture.home(),&secret).unwrap();resolute::daemon::devices::take_off(&door.fixture.home(),&id).unwrap();
    let began=std::time::Instant::now();let mut closed=false;
    while began.elapsed()<std::time::Duration::from_secs(3) {let mut line=String::new();match read.read_line(&mut line) {Ok(0)=>{closed=true;break;},Ok(_)=>assert!(line.trim().is_empty(),"revoked stream received state: {line}"),Err(_)=>break}}
    assert!(closed,"a revoked page's original stream kept running");
}

#[test]
fn a_revoked_page_cannot_use_a_previously_admitted_handle() {
    let door=Door::open("revoked-body");let secret=door.paired_device();let (_,signed)=door.hello(&secret);let token=signed["token"].as_str().unwrap();
    let page=door.surface.access.find(token).unwrap();
    let before=door.surface.handle_one_message(&page,"{\"type\":\"list\"}");assert!(before["messages"].as_array().is_some_and(|rows|!rows.is_empty()));
    let id=resolute::daemon::devices::signs_in(&door.fixture.home(),&secret).unwrap();resolute::daemon::devices::take_off(&door.fixture.home(),&id).unwrap();
    let after=door.surface.handle_one_message(&page,"{\"type\":\"list\"}");
    assert!(after.to_string().contains("not paired") || after.to_string().contains("not authorized"),"a previously admitted handle still calls the daemon after revocation: {after}");
    assert_eq!(door.post("/api/call",Some(token),json!({"type":"list"})).0,401);
}

#[test]
fn unauthenticated_routes_do_not_read_state_and_pairing_caps_and_labels_hold() {
    let door=Door::open("pair-controls");
    for path in ["/api/call","/api/devices"] {assert_eq!(door.post(path,None,json!({"type":"list","action":"list"})).0,401);}
    let attack="Tablet\u{1b}[2J\u{202e}spoof";
    for _ in 0..resolute::daemon::devices::MOST_WAITING_FROM_ONE_ADDRESS {assert_eq!(door.post("/api/pair",None,json!({"label":attack})).0,200);}
    assert_eq!(door.post("/api/pair",None,json!({"label":"Flood"})).0,429);
    let book=resolute::daemon::devices::read_the_book(&door.fixture.home()).unwrap();assert_eq!(book.waiting.len(),resolute::daemon::devices::MOST_WAITING_FROM_ONE_ADDRESS);
    for row in book.waiting {assert!(!row.label.chars().any(|ch|ch.is_control() || ch=='\u{202e}'));assert_eq!(row.from,"127.0.0.1");}
    let listed=door.fixture.cli(&["devices"]).all();assert!(!listed.contains('\u{1b}'));assert!(!listed.contains('\u{202e}'));
}

#[test]
fn revocation_during_a_delayed_body_refuses_calls_and_device_changes() {
    for path in ["/api/call", "/api/devices"] {
        let door=Door::open("revoked-delayed-http");let secret=door.paired_device();let (_,signed)=door.hello(&secret);let token=signed["token"].as_str().unwrap();
        let body=if path=="/api/call" {json!({"type":"list"})} else {json!({"action":"list"})}.to_string();
        let mut wire=TcpStream::connect(("127.0.0.1",door.server.port)).unwrap();wire.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        write!(wire,"POST {path} HTTP/1.1\r\nHost: resolute-box:1776\r\nOrigin: http://resolute-box:1776\r\nX-Resolute-Token: {token}\r\nContent-Length: {}\r\n\r\n{}",body.len(),&body[..1]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let id=resolute::daemon::devices::signs_in(&door.fixture.home(),&secret).unwrap();resolute::daemon::devices::take_off(&door.fixture.home(),&id).unwrap();
        wire.write_all(&body.as_bytes()[1..]).unwrap();let mut reply=String::new();wire.read_to_string(&mut reply).unwrap();
        assert!(reply.contains("not paired") || reply.contains("not authorized"),"revoked body reached {path}: {reply}");assert!(!reply.contains("\"sessions\"") && !reply.contains("\"paired\":"));
    }
}

#[test]
fn a_new_provider_with_an_exact_existing_key_is_refused_but_an_edit_is_explicit() {
    let door=Door::open("provider-create-intent");let secret=door.paired_device();let (_,signed)=door.hello(&secret);let token=signed["token"].as_str().unwrap();
    let layout=Layout::at(door.fixture.home());resolute::daemon::models::keep_the_choice(&layout,None,"Own Cloud","http://127.0.0.1:1/v1","").unwrap();let before=common::reads::must_read(&layout.config());
    let (_,answer)=door.post("/api/call",Some(token),json!({"type":"provider.save","provider":"own-cloud","base_url":"http://127.0.0.1:2/v1","api_key":"","create":true}));
    assert!(answer.to_string().contains("already configured"),"the new-provider form silently edited an existing key: {answer}");assert_eq!(common::reads::must_read(&layout.config()),before);
    let (_,answer)=door.post("/api/call",Some(token),json!({"type":"provider.save","provider":"own-cloud","base_url":"http://127.0.0.1:2/v1","api_key":"","create":false}));assert!(!answer.to_string().contains("already configured"));assert!(common::reads::must_read(&layout.config()).contains("127.0.0.1:2"));
}

#[test]
fn an_invalid_creation_flag_cannot_silently_become_an_existing_provider_edit() {
    let door=Door::open("provider-create-type");let secret=door.paired_device();let (_,signed)=door.hello(&secret);let token=signed["token"].as_str().unwrap();let layout=Layout::at(door.fixture.home());resolute::daemon::models::keep_the_choice(&layout,None,"Own Cloud","http://127.0.0.1:1/v1","").unwrap();let before=common::reads::must_read(&layout.config());
    for create in [json!("true"),json!(0),json!({}),Value::Null] {
        let (_,answer)=door.post("/api/call",Some(token),json!({"type":"provider.save","provider":"own-cloud","base_url":"http://127.0.0.1:2/v1","api_key":"","create":create}));
        assert!(answer.to_string().contains("true or false"),"an invalid creation flag became an edit: {answer}");assert_eq!(common::reads::must_read(&layout.config()),before);
    }
    let (_,answer)=door.post("/api/call",Some(token),json!({"type":"provider.save","provider":"Fresh Cloud","base_url":"http://127.0.0.1:1/v1","api_key":"","create":true}));assert!(!answer.to_string().contains("true or false"));assert!(common::reads::must_read(&layout.config()).contains("Fresh Cloud"));
}

mod common;
#[path="common/processes.rs"]
mod processes;
#[path="common/terminal.rs"]
mod terminal;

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
        let bind = reachable.bind.clone();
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
        let held = registry.clone();
        let access = Arc::new(browser::Access::new(launch.clone(), browser::UNREACHED_GRACE));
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
        (status, json)
    }

    fn launch_page(&self) -> String {
        let (status, reply) = self.post("/api/hello", None, json!({"launch": self.launch}));
        assert_eq!(status, 200, "{reply}");
        assert_eq!(reply["password_required"], true);
        reply["token"].as_str().unwrap().to_string()
    }

    fn drop_stream(&self, token: &str) {
        assert_eq!(self.send("resolute-box:1776", "GET", "/api/stream", Some(token), "", Value::Null).0, 200);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while self.access.find(token).is_some() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(self.access.find(token).is_none(), "the daemon did not observe the dropped stream");
    }

    fn password(&self, token: &str, action: &str, password: &str) -> (u16, Value) {
        self.post("/api/devices", Some(token), json!({"action":action,"password":password}))
    }
}

const PASSWORD: &str = "correct horse battery";
const REPLACEMENT: &str = "replacement horse battery";

#[test]
fn a_launch_page_selects_one_password_and_keeps_it_across_its_own_renewal() {
    let door = Door::open("user-password-first");
    let token = door.launch_page();
    let (status, _) = door.post("/api/call", Some(&token), json!({"type":"version"}));
    assert_eq!(status, 403);
    let (status, list) = door.post("/api/devices", Some(&token), json!({"action":"list"}));
    assert_eq!(status, 403, "{list}");
    let (status, reply) = door.password(&token, "password_setup", PASSWORD);
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["unlocked"], true);
    let (status, reply) = door.post("/api/call", Some(&token), json!({"type":"version"}));
    assert_eq!(status, 200, "{reply}");
    assert!(reply["messages"].as_array().unwrap().iter().all(|frame| frame["type"] != "error"), "{reply}");
    let (status, _) = door.password(&token, "password_setup", "different horse battery");
    assert_eq!(status, 403);
    let spare = door.access.spare_launch_token_for(&token);
    door.drop_stream(&token);
    let (status, renewed) = door.post("/api/hello", None, json!({"launch":spare,"token":token}));
    assert_eq!(status, 200, "{renewed}");
    assert_eq!(renewed["password_required"], false);
    let next = renewed["token"].as_str().unwrap();
    assert_eq!(door.post("/api/call", Some(next), json!({"type":"version"})).0, 200);
    assert_ne!(door.post("/api/call", Some(&token), json!({"type":"version"})).0, 200);
    let other_launch = door.access.launch_token();
    let (_, other) = door.post("/api/hello", None, json!({"launch":other_launch}));
    assert_eq!(other["password_required"], true);
    assert_eq!(door.post("/api/call", other["token"].as_str(), json!({"type":"version"})).0, 403);

}

#[test]
fn a_signed_in_dashboard_approves_a_code_without_pin_or_level_then_the_new_device_needs_the_password() {
    let door = Door::open("user-password-pair");
    let token = door.launch_page();
    assert_eq!(door.password(&token, "password_setup", PASSWORD).0, 200);
    let (status, asked) = door.send("resolute-box:1776", "POST", "/api/pair", None, "Origin: http://resolute-box:1776\r\nX-Forwarded-For: 100.100.100.1\r\n", json!({"label":"Phone"}));
    assert_eq!(status, 200, "{asked}");
    let pairing = asked["pairing"].as_str().unwrap();
    let code = asked["code"].as_str().unwrap();
    let (status, listed) = door.post("/api/devices", Some(&token), json!({"action":"list"}));
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["waiting"][0]["code"], code);
    let (status, approved) = door.post("/api/devices", Some(&token), json!({"action":"approve","code":code}));
    assert_eq!(status, 200, "{approved}");
    let (status, handed) = door.post("/api/pair/wait", None, json!({"pairing":pairing}));
    assert_eq!(status, 200, "{handed}");
    let (status, signed) = door.post("/api/hello", None, json!({"device":handed["device"]}));
    assert_eq!(status, 200, "{signed}");
    assert_eq!(signed["password_required"], true);
    let other = signed["token"].as_str().unwrap();
    assert_eq!(door.post("/api/call", Some(other), json!({"type":"version"})).0, 403);
    assert_eq!(door.password(other, "unlock", PASSWORD).0, 200);
    let spare = signed["launch"].as_str().expect("paired pages need their own renewal capability");
    door.drop_stream(other);
    let (status, renewed) = door.post("/api/hello", None, json!({"launch":spare,"token":other}));
    assert_eq!(status, 200, "{renewed}");
    assert_eq!(renewed["password_required"], false);
    let other = renewed["token"].as_str().unwrap();
    let (_, listed) = door.post("/api/devices", Some(other), json!({"action":"list"}));
    assert_eq!(listed["this_page"]["level"], "admin");
    let id = listed["paired"][0]["id"].as_str().unwrap();
    assert_eq!(door.post("/api/devices", Some(&token), json!({"action":"revoke","id":id})).0, 200);
    assert_ne!(door.post("/api/call", Some(other), json!({"type":"version"})).1["messages"][0]["type"], "reply");
}

#[test]
fn three_wrong_passwords_hold_the_page_with_a_countdown_the_terminal_stays_free_and_only_the_reset_clears_it() {
    let door = Door::open("user-password-lockout");
    let token = door.launch_page();
    assert_eq!(door.password(&token, "password_setup", PASSWORD).0, 200);
    for _ in 0..3 { assert_eq!(door.password(&token, "unlock", "wrong horse battery").0, 403); }
    let (status, reply) = door.password(&token, "unlock", PASSWORD);
    assert_eq!(status, 403, "{reply}");
    assert!(reply["locked_seconds"].as_u64().unwrap() >= 1790, "{reply}");
    let reset = reply["reset_command"].as_str().unwrap_or_default();
    assert!(reset.starts_with("sudo ") && reset.ends_with(" setup credentials"), "the page is not given a reset command it can show: {reply}");
    assert_eq!(reset, resolute::daemon::credentials::reset_command_naming(std::env::current_exe().ok().as_deref(), None), "{reply}");
    assert_eq!(door.post("/api/devices", Some(&token), json!({"action":"password_reset"})).0, 400);
    let (leader, follower) = terminal::a_terminal();
    let input = std::fs::File::from(follower);
    let mut child = processes::Owned::adopt(std::process::Command::new(common::BIN).args(["setup","credentials"]).env("RESOLUTE_HOME",door.fixture.home()).env_remove("RESOLUTE_TOOL_OWNER").current_dir(door.fixture.project()).stdin(input.try_clone().unwrap()).stdout(input.try_clone().unwrap()).stderr(input).spawn().unwrap());
    let mut screen = terminal::Screen::on(leader);
    assert!(screen.wait_for("Current user password",std::time::Duration::from_secs(10)),"{}",screen.said);
    screen.type_in(PASSWORD);
    assert!(screen.wait_for("User password",std::time::Duration::from_secs(10)),"a page's wrong passwords held the terminal on this machine: {}",screen.said);
    screen.type_in(REPLACEMENT);
    assert!(screen.wait_for("Repeat password",std::time::Duration::from_secs(10)),"{}",screen.said);
    screen.type_in(REPLACEMENT);
    assert!(screen.wait_for("User password set",std::time::Duration::from_secs(20)),"the terminal could not change the password while a page was held: {}",screen.said);
    assert!(child.wait().unwrap().success(), "{}", screen.said);
    assert!(screen.said.contains("stays held"), "a non-root password change did not say the held page stays held: {}", screen.said);
    assert_eq!(door.password(&token, "unlock", REPLACEMENT).0, 403, "a non-root password change at the terminal cleared the page's hold");
    resolute::daemon::credentials::reset_sign_in_hold(&door.fixture.home()).unwrap();
    assert_eq!(door.password(&token, "unlock", REPLACEMENT).0, 200);
}

#[test]
fn a_destructive_command_rejects_bare_approval_and_the_old_phrase_and_checks_the_user_password() {
    use resolute::daemon::{conn, perm, protocol::Answer};
    let door = Door::open("user-password-destructive");
    resolute::daemon::credentials::set_the_password(&door.fixture.home(), PASSWORD).unwrap();
    let broker = door.registry.broker().clone();
    let waiter = broker.clone();
    let asked = std::thread::spawn(move || waiter.request(perm::Pending { needs_user_password: true,
        session_id:"s_password".into(), call_id:"c_password".into(), tool:"Bash".into(),
        summary:"Disk wipe".into(), whole:"wipefs --all disk.img".into(), classification:"write".into(),
        sandbox:String::new(), grant_scope:String::new(), folder_scope:String::new(), facts:Vec::new(), details:Vec::new(),
        kind:"catastrophic".into(), heading:"Disk wipe".into(), confirm:true, answer:None, operator:None, reach:None,
    }));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while broker.outstanding("s_password").is_empty() && std::time::Instant::now() < deadline { std::thread::sleep(std::time::Duration::from_millis(10)); }
    assert!(!broker.outstanding("s_password").is_empty());
    let question_id = broker.outstanding("s_password")[0].call_id.clone();
    assert_eq!(broker.outstanding("s_password")[0].whole, "wipefs --all disk.img");
    assert!(broker.decide("s_password", &question_id, Answer::Once, "connector").is_err());
    assert!(broker.decide_with_phrase("s_password", &question_id, Answer::Once, "connector", Some(resolute::sandbox::catastrophic::CONFIRM_PHRASE)).is_err());
    assert!(conn::a_destructive_answer_checked(&door.registry, "s_password", &question_id, Answer::Once, None, "local operator").is_err());
    assert!(conn::a_destructive_answer_checked(&door.registry, "s_password", &question_id, Answer::Once, Some("wrong horse battery"), "local operator").is_err());
    let verified = conn::a_destructive_answer_checked(&door.registry, "s_password", &question_id, Answer::Once, Some(PASSWORD), "local operator").unwrap();
    assert!(verified);
    broker.decide_credentialed("s_password", &question_id, Answer::Once, "local operator", None, None, verified).unwrap();
    assert!(matches!(asked.join().unwrap(), perm::Outcome::Decided {answer:Answer::Once,..}));
}

#[test]
fn an_approved_browser_signs_in_by_its_key_on_refresh_and_still_needs_the_password() {
    use ed25519_dalek::Signer;
    let door = Door::open("user-password-key-refresh");
    let key = ed25519_dalek::SigningKey::from_bytes(&[29; 32]);
    let hex = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let public = hex(key.verifying_key().as_bytes());
    let (status, first) = door.post("/api/hello", None, json!({"launch":door.launch,"sign_in_key":public,"label":"Browser"}));
    assert_eq!(status, 200, "{first}");
    let token = first["token"].as_str().unwrap();
    assert!(first.get("device_id").is_none(), "a launch page was paired before any user password existed: {first}");
    let (status, selected) = door.post("/api/devices", Some(token), json!({"action":"password_setup","password":PASSWORD,"sign_in_key":public,"label":"Browser"}));
    assert_eq!(status, 200, "{selected}");
    let id = selected["device_id"].as_str().unwrap();
    let book = resolute::daemon::devices::read_the_book(&door.fixture.home()).unwrap();
    assert!(book.paired.iter().find(|row| row.id == id).unwrap().last_seen > 0, "the launch sign-in is shown as never");
    let (_, initial) = door.post("/api/devices",Some(token),json!({"action":"list"}));
    assert_eq!(initial["this_page"]["device"],id);
    for _ in 0..2 {
        let (status, hello) = door.post("/api/hello", None, json!({"device_id":id}));
        assert_eq!(status, 200, "{hello}");
        let nonce = hello["nonce"].as_str().unwrap();
        let message = resolute::daemon::devices::signed_hello_bytes(nonce, id, "http://resolute-box:1776", None);
        let signature = hex(&key.sign(message.as_bytes()).to_bytes());
        let (status, signed) = door.post("/api/hello", None, json!({"device_id":id,"nonce":nonce,"signature":signature}));
        assert_eq!(status, 200, "{signed}");
        assert_eq!(signed["password_required"], true);
        let next = signed["token"].as_str().unwrap();
        assert_eq!(door.post("/api/call", Some(next), json!({"type":"version"})).0, 403);
        assert_eq!(door.password(next, "unlock", PASSWORD).0, 200);
    }
    let (_, listed) = door.post("/api/devices", Some(token), json!({"action":"list"}));
    assert!(listed["paired"][0]["last_seen"].as_i64().unwrap() > 0, "{listed}");
}

#[test]
fn changing_the_one_user_password_rewraps_every_registered_backup_for_restore_on_a_new_machine() {
    let door = Door::open("user-password-backups");
    let token = door.launch_page();
    assert_eq!(door.password(&token, "password_setup", PASSWORD).0, 200);
    let home = door.fixture.home();
    std::fs::write(home.join("kept.txt"), "kept bytes").unwrap();
    let root = home.parent().unwrap();
    let mut copies = Vec::new();
    for name in ["first-backup", "second-backup"] {
        let folder = root.join(name);
        resolute::backup::initialize_backup_folder(&home, &folder, PASSWORD, "operator").unwrap();
        let plan = resolute::backup::BackupPlan {enabled:true,time:"03:15".into(),days:vec!["every".into()],keep:3,folder:folder.clone(),max_size:None};
        let snapshot = resolute::backup::create_backup_snapshot(&home, &plan, 1, u64::MAX).unwrap().snapshot.unwrap();
        copies.push((folder,snapshot));
    }
    let new = "different horse battery";
    let (status, reply) = door.send_to_within(std::time::Duration::from_secs(20), door.bind.as_str(), "resolute-box:1776", "POST", "/api/devices", Some(&token), "Origin: http://resolute-box:1776\r\n", json!({"action":"password_change","password":PASSWORD,"new_password":new}));
    assert_eq!(status, 200, "{reply}");
    for (index, (folder, snapshot)) in copies.iter().enumerate() {
        let restored = root.join(format!("new-machine-{index}"));
        assert!(common::restore_snapshot(folder, snapshot, PASSWORD, &restored).is_err());
        common::restore_snapshot(folder, snapshot, new, &restored).unwrap();
        assert_eq!(std::fs::read_to_string(restored.join("kept.txt")).unwrap(), "kept bytes");
    }
    assert_eq!(door.password(&token, "unlock", new).0, 200);
}

#[test]
fn the_page_that_sets_or_changes_the_user_password_keeps_the_person_key_opening_with_it() {
    let door = Door::open("user-password-person-key");
    let token = door.launch_page();
    let (status, made) = door.password(&token, "password_setup", PASSWORD);
    assert_eq!(status, 200, "{made}");
    let home = door.fixture.home();
    let log = Layout::at(&home).daemon_log();
    let said = std::fs::read_to_string(&log).unwrap();
    let member = said
        .split("Your key for shared Projects was made and is open; nothing to do now. It is sealed under your user password, and shared Projects know you by its member id ")
        .nth(1)
        .and_then(|rest| rest.split('.').next())
        .unwrap_or_else(|| panic!("setting the user password on the page made no person key:\n{said}"))
        .to_string();
    assert!(!member.is_empty(), "the control failed: the daemon log names no member id:\n{said}");
    assert!(made.get("person_key").is_none(), "a sign-in that opened the person key without trouble put a notice on the page: {made}");
    let (status, signed_in) = door.password(&token, "unlock", PASSWORD);
    assert_eq!(status, 200, "{signed_in}");
    assert!(signed_in.get("person_key").is_none(), "an ordinary sign-in that opened the person key put a notice on the page: {signed_in}");
    let store = home.join(resolute::projects::person::STORE_DIR).join(resolute::projects::person::STORE_FILE);
    let made = std::fs::read(&store).unwrap();
    let new = "different horse battery";
    let (status, reply) = door.send_to_within(std::time::Duration::from_secs(20), door.bind.as_str(), "resolute-box:1776", "POST", "/api/devices", Some(&token), "Origin: http://resolute-box:1776\r\n", json!({"action":"password_change","password":PASSWORD,"new_password":new}));
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["person_key"], json!(format!("Your key for shared Projects was kept; nothing to do now. It is sealed under your user password, and shared Projects know you by its member id {member}.")), "the page that changed the password was not told about the person key: {reply}");
    let said = std::fs::read_to_string(&log).unwrap();
    assert!(said.contains(&format!("Your key for shared Projects was kept; nothing to do now. It is sealed under your user password, and shared Projects know you by its member id {member}.")), "a password change on the page left the person key sealed under the old password:\n{said}");
    assert_ne!(std::fs::read(&store).unwrap(), made, "the person key was not rewrapped under the new password");
}

#[test]
fn a_page_that_sets_a_password_other_than_the_one_a_restored_person_key_was_sealed_under_is_told_so() {
    let door = Door::open("user-password-person-key-restored");
    let home = door.fixture.home();
    let restored = resolute::projects::person::keep_the_person_key_after_the_password_is_set(&home, "earlier horse battery").unwrap();
    assert!(restored.starts_with("Your key for shared Projects was made"), "{restored}");
    let store = home.join(resolute::projects::person::STORE_DIR).join(resolute::projects::person::STORE_FILE);
    let before = std::fs::read(&store).unwrap();
    let token = door.launch_page();
    let (status, reply) = door.password(&token, "password_setup", PASSWORD);
    assert_eq!(status, 200, "{reply}");
    let told = reply["person_key"].as_str().unwrap_or_else(|| panic!("the page was not told that the person key does not open with its new password: {reply}"));
    assert!(told.contains("sealed under an earlier one") && told.contains("restore the store from an encrypted backup") && told.contains("fresh invite"), "{told}");
    assert_eq!(std::fs::read(&store).unwrap(), before, "setting a different password replaced the restored person key");
}

#[test]
fn migration_keeps_the_existing_password_and_approved_devices_but_retires_pin_keys_and_levels() {
    let door = Door::open("user-password-migration");
    resolute::daemon::credentials::set_the_password(&door.fixture.home(), PASSWORD).unwrap();
    let token = door.launch_page();
    assert_eq!(door.password(&token, "unlock", PASSWORD).0, 200);
    let verifier = std::fs::read(resolute::daemon::credentials::password_path(&door.fixture.home())).unwrap();
    for (index, level) in resolute::daemon::levels::Level::ALL.iter().enumerate() {
        let (pairing, code) = resolute::daemon::devices::ask_to_pair(&door.fixture.home(), &format!("Legacy {index}"), &format!("192.0.2.{}",index+1)).unwrap();
        resolute::daemon::devices::approve_code(&door.fixture.home(), &code, *level).unwrap();
        let handed = resolute::daemon::devices::approval_for(&door.fixture.home(), &pairing).unwrap().unwrap();
        let id = handed.device_id.clone();
        assert_eq!(resolute::daemon::devices::level_of(&door.fixture.home(), &id), Some(resolute::daemon::levels::Level::Admin));
    }
    let path = resolute::daemon::devices::book_path(&door.fixture.home());
    let mut legacy: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for row in legacy["paired"].as_array_mut().unwrap() {
        row["public_key"] = json!("11".repeat(32));
        row["wrong_pins"] = json!(3);
        row["suspended_at"] = json!(1);
    }
    std::fs::write(&path,legacy.to_string()).unwrap();
    let (_, listed) = door.post("/api/devices", Some(&token), json!({"action":"list"}));
    let migrated = resolute::daemon::devices::read_the_book(&door.fixture.home()).unwrap();
    assert!(migrated.paired.iter().all(|row| row.public_key.is_none() && row.wrong_pins == 0 && row.suspended_at.is_none()));
    assert_eq!(listed["paired"].as_array().unwrap().len(),3);
    assert!(listed["notice"].as_str().unwrap().contains("Paired devices remain approved"));
    assert_eq!(std::fs::read(resolute::daemon::credentials::password_path(&door.fixture.home())).unwrap(),verifier);
    for action in ["enroll","level","clear"] {
        let (status, reply) = door.post("/api/devices", Some(&token), json!({"action":action}));
        assert_eq!(status,400,"{reply}");
        assert_eq!(reply["error"].as_str().unwrap(), "Device PINs and levels are not supported. Every approved device has full access after entering the user password. The operator can remove a device in Settings > Devices.");
    }
}

#[test]
fn removing_a_launch_enrolled_browser_revokes_its_current_page_and_spare() {
    let door = Door::open("user-password-launch-removal");
    let key = ed25519_dalek::SigningKey::from_bytes(&[37;32]);
    let public = key.verifying_key().as_bytes().iter().map(|byte|format!("{byte:02x}")).collect::<String>();
    let (_, hello) = door.post("/api/hello",None,json!({"launch":door.launch,"sign_in_key":public,"label":"First browser"}));
    let token = hello["token"].as_str().unwrap();
    let spare = hello["launch"].as_str().unwrap();
    assert!(hello.get("device_id").is_none(), "a launch page was paired before any user password existed: {hello}");
    let (status, selected) = door.post("/api/devices",Some(token),json!({"action":"password_setup","password":PASSWORD,"sign_in_key":public,"label":"First browser"}));
    assert_eq!(status,200,"{selected}");
    let (status,reply) = door.post("/api/devices",Some(token),json!({"action":"revoke","id":selected["device_id"]}));
    assert_eq!(status,200,"{reply}");
    assert_ne!(door.post("/api/call",Some(token),json!({"type":"version"})).0,200,"removing a browser left its launch page authorized");
    assert_ne!(door.post("/api/hello",None,json!({"launch":spare,"token":token})).0,200,"removing a browser left its launch spare authorized");
}

#[test]
fn suspended_unlock_and_lift_count_nothing_and_only_home_lifts() {
    let door = Door::open("suspended-lockdown");
    let (_, signed) = door.post("/api/hello",None,json!({"launch":door.launch}));
    let home = signed["token"].as_str().unwrap();
    assert_eq!(door.password(home,"password_setup",PASSWORD).0,200);
    let (_, signed) = door.post("/api/hello",None,json!({"launch":door.access.launch_token()}));
    let away = signed["token"].as_str().unwrap();
    assert_eq!(door.password(away,"unlock",PASSWORD).0,200);
    assert_eq!(door.post("/api/devices",Some(home),json!({"action":"lockdown"})).0,200);
    let counter = door.fixture.home().join("user_password_sign_in.json");
    let before = common::reads::absent_or_read(&counter);
    for action in ["unlock","lift"] {
        let (status,reply) = door.send("resolute-box:1776","POST","/api/devices",Some(away),"Origin: http://resolute-box:1776\r\nX-Forwarded-For: 100.101.102.103\r\n",json!({"action":action,"password":"wrong horse battery"}));
        assert_ne!(status,200,"suspended {action}: {reply}");
        assert!(reply.to_string().contains("locked down"),"{reply}");
        assert_eq!(common::reads::absent_or_read(&counter),before,"suspended {action} consumed an attempt");
    }
    assert_eq!(door.post("/api/devices",Some(home),json!({"action":"lift","password":PASSWORD})).0,200);
}

#[test]
fn tool_reset_and_launch_minting_refuse_and_a_piped_reset_changes_nothing() {
    use std::process::{Command,Stdio};
    let f = Fixture::new("tool-reset");
    f.write_config("[dashboard]\nport = 0\n");
    resolute::daemon::credentials::set_the_password(&f.home(),PASSWORD).unwrap();
    let _daemon = f.start_daemon();
    let file = f.home().join("admin_password.json");
    let before = std::fs::read(&file).unwrap();
    for (args, owner) in [(vec!["setup","credentials"],true),(vec!["dashboard"],true),(vec!["setup","credentials"],false)] {
        let mut command = Command::new(common::BIN);
        command.args(args).env("RESOLUTE_HOME",f.home()).current_dir(f.project()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if owner { command.env("RESOLUTE_TOOL_OWNER","s_injected"); } else { command.env_remove("RESOLUTE_TOOL_OWNER"); }
        let mut child = processes::Owned::adopt(command.spawn().unwrap());
        if let Some(mut input) = child.take_stdin() { let _ = input.write_all(b"different horse battery\ndifferent horse battery\n"); }
        let out = child.output().unwrap();
        assert!(!out.status.success(),"reset/mint accepted tool or pipe");
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(said.contains("operator") && (said.contains("terminal") || said.contains("TTY")),"{said}");
        assert_eq!(std::fs::read(&file).unwrap(),before);
    }
}

#[test]
fn the_reset_a_refusal_prints_names_the_data_home_it_was_started_with_made_absolute() {
    use std::process::{Command,Stdio};
    let f = Fixture::new("reset-names-its-home");
    let relative = "kept-home";
    let mut command = Command::new(common::BIN);
    command.args(["setup","credentials"]).env("RESOLUTE_HOME",relative).env_remove("RESOLUTE_TOOL_OWNER").current_dir(f.project()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = processes::Owned::adopt(command.spawn().unwrap()).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && said.contains("TTY"), "control: a piped reset was not refused for its missing terminal: {said}");
    let absolute = f.project().canonicalize().unwrap_or(f.project()).join(relative);
    let named = resolute::daemon::credentials::reset_command_naming(std::path::Path::new(common::BIN).canonicalize().ok().as_deref(), Some(absolute.as_os_str()));
    assert!(named.contains(&absolute.display().to_string()) && said.contains(&named), "the printed reset does not name the data home this command was started with, made absolute ({named}): {said}");
}

#[test]
fn one_pages_unlock_and_lift_share_its_three_attempts_and_leave_backup_on_this_machine_free() {
    let door = Door::open("shared-attempt-counter");
    let (_,signed)=door.post("/api/hello",None,json!({"launch":door.launch}));
    let token=signed["token"].as_str().unwrap();
    assert_eq!(door.password(token,"password_setup",PASSWORD).0,200);
    assert_eq!(door.post("/api/devices",Some(token),json!({"action":"lockdown"})).0,200);
    assert_ne!(door.password(token,"unlock","wrong horse battery").0,200);
    assert_ne!(door.post("/api/devices",Some(token),json!({"action":"lift","password":"wrong horse battery"})).0,200);
    assert_ne!(door.post("/api/devices",Some(token),json!({"action":"lift","password":"wrong horse battery"})).0,200);
    let (status,said)=door.post("/api/devices",Some(token),json!({"action":"lift","password":PASSWORD}));
    assert!(status!=200 && said.to_string().contains("Sign-in is locked"),"a page's unlock and lift did not share its counter: {status} {said}");
    let plan=resolute::backup::BackupPlan{enabled:false,time:"03:15".into(),days:vec!["every".into()],keep:3,folder:door.fixture.root.join("copies"),max_size:None};
    let backup=resolute::daemon::backups::prepare_operator_backup(&door.fixture.home(),&plan,PASSWORD,"page backup");
    assert!(!backup.as_ref().err().is_some_and(|why| why.contains("Sign-in is locked")),"one page's hold held the backup on this machine: {:?}",backup.as_ref().err());
}

#[test]
fn legacy_limited_devices_get_an_individual_warning_once() {
    use resolute::daemon::{devices,levels::Level};
    let f=Fixture::new("device-migration-notice");
    resolute::daemon::credentials::set_the_password(&f.home(),PASSWORD).unwrap();
    let (_,code)=devices::ask_to_pair(&f.home(),"Tablet","home").unwrap();
    devices::approve_code(&f.home(),&code,Level::Read).unwrap();
    let first=devices::the_devices(&f.home()).unwrap();
    let notice=first["paired"][0]["migration_notice"].as_str().unwrap_or_default();
    assert!(notice.contains("was watch-only; now full access; Remove if that is not wanted"),"{first}");
    assert!(resolute::cli::devices_cmd::render_devices(&first).contains(notice));
    let second=devices::the_devices(&f.home()).unwrap();
    assert!(second["paired"][0]["migration_notice"].is_null(),"warning not delivered once: {second}");
}

#[test]
fn only_the_listed_destructive_patterns_require_password_and_other_confirmations_keep_the_phrase() {
    use resolute::cli::ui::permission::Prompt;
    for pattern in ["Recursive delete root","Force-format","DD to disk","Delete user account","Unreadable destructive command","Unreadable command authority"] {
        assert!(Prompt::Catastrophic{risk:String::new(),command:String::new(),pattern:pattern.into()}.needs_user_password(),"{pattern}");
    }
    for pattern in ["Sudo","Force push","Unreadable program"] {
        assert!(!Prompt::Catastrophic{risk:String::new(),command:String::new(),pattern:pattern.into()}.needs_user_password(),"{pattern}");
    }
}

#[test]
fn tailnet_peer_is_suspended_by_lockdown_while_loopback_is_home() {
    let door=Door::open("tailnet-lockdown");
    let (_,signed)=door.post("/api/hello",None,json!({"launch":door.launch}));
    let token=signed["token"].as_str().unwrap();
    assert_eq!(door.password(token,"password_setup",PASSWORD).0,200);
    let page=door.access.find(token).unwrap();
    let (_,other)=door.post("/api/hello",None,json!({"launch":door.access.launch_token()}));
    let home_page=door.access.find(other["token"].as_str().unwrap()).unwrap();
    page.now_from(Some("100.101.102.103".parse().unwrap()));
    resolute::daemon::devices::lock_down(&door.fixture.home()).unwrap();
    assert!(page.suspended_by_a_lockdown(&door.fixture.home()),"tailnet peer was home under lockdown");
    assert!(!home_page.suspended_by_a_lockdown(&door.fixture.home()),"loopback control was suspended");
}

#[test]
fn backup_cli_and_dashboard_each_hold_only_themselves() {
    for source in ["backup-cli", "dashboard"] {
        let door = Door::open(&format!("backup-counter-{source}"));
        let token = door.launch_page();
        assert_eq!(door.password(&token, "password_setup", PASSWORD).0, 200);
        let home = door.fixture.home();
        let folder = door.fixture.root.join("copies");
        resolute::backup::initialize_backup_folder(&home, &folder, PASSWORD, "operator").unwrap();
        let registry = home.join(resolute::backup::BACKUP_FOLDER_REGISTRY);
        let original = std::fs::read(&registry).unwrap();
        for _ in 0..3 {
            if source == "backup-cli" {
                let run = door.fixture.cli_stdin(&["backup", "forget", folder.to_str().unwrap()], "wrong horse battery\n");
                assert!(!run.ok, "{}", run.all());
            } else {
                assert_eq!(door.password(&token, "unlock", "wrong horse battery").0, 403);
            }
        }
        let (status, reply) = door.password(&token, "unlock", PASSWORD);
        let fresh = door.fixture.root.join("new-copies");
        let initialized = resolute::backup::initialize_backup_folder(&home, &fresh, PASSWORD, "another operator");
        if source == "backup-cli" {
            assert_eq!(status, 200, "the terminal's wrong passwords held the dashboard: {reply}");
            let err = initialized.unwrap_err();
            assert!(err.contains("Sign-in is locked"), "the terminal's hold did not stop folder initialization on this machine: {err}");
            assert!(!fresh.exists());
            assert_eq!(std::fs::read(&registry).unwrap(), original);
        } else {
            assert_eq!(status, 403, "three wrong passwords did not hold the page: {reply}");
            assert!(reply["locked_seconds"].as_u64().unwrap_or(0) >= 1790, "{reply}");
            initialized.expect("the page's hold stopped folder initialization on this machine");
        }
    }
}

#[test]
fn backup_folder_initialization_counts_on_this_machine_and_not_into_dashboard_sign_in() {
    let door = Door::open("backup-initialize-counter");
    let token = door.launch_page();
    assert_eq!(door.password(&token, "password_setup", PASSWORD).0, 200);
    let folder = door.fixture.root.join("copies");
    for n in 0..3 {
        assert!(resolute::backup::initialize_backup_folder(&door.fixture.home(), &folder, "wrong horse battery", &format!("source {n}")).is_err());
    }
    let held = resolute::backup::initialize_backup_folder(&door.fixture.home(), &folder, PASSWORD, "source again").unwrap_err();
    assert!(held.contains("Sign-in is locked"), "three initialization guesses did not hold this machine: {held}");
    let (status, reply) = door.password(&token, "unlock", PASSWORD);
    assert_eq!(status, 200, "initialization guesses on this machine held the dashboard: {reply}");
    assert!(!folder.exists());
}

#[test]
fn password_change_and_reset_relock_renewal_but_unchanged_password_does_not() {
    let door=Door::open("page-password-generation");
    let a=door.launch_page();
    assert_eq!(door.password(&a,"password_setup",PASSWORD).0,200);
    let spare=door.access.spare_launch_token_for(&a);
    let (_,control)=door.post("/api/hello",None,json!({"token":a,"launch":spare}));
    assert_eq!(control["password_required"],false,"{control}");
    let a=control["token"].as_str().unwrap();
    let mut stream=TcpStream::connect(("127.0.0.1",door.server.port)).unwrap();
    stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
    write!(stream,"GET /api/stream HTTP/1.1\r\nHost: resolute-box:1776\r\nX-Resolute-Token: {a}\r\n\r\n").unwrap();
    let mut head=Vec::new();
    while !head.ends_with(b"\r\n\r\n") { let mut byte=[0];stream.read_exact(&mut byte).unwrap();head.push(byte[0]); }
    assert!(String::from_utf8_lossy(&head).starts_with("HTTP/1.1 200"));
    let first:Value=serde_json::from_slice(&std::fs::read(door.fixture.home().join("admin_password.json")).unwrap()).unwrap();

    let (_,b)=door.post("/api/hello",None,json!({"launch":door.access.launch_token()}));
    let b=b["token"].as_str().unwrap();
    assert_eq!(door.password(b,"unlock",PASSWORD).0,200);
    let new="replacement horse battery";
    let (status,changed)=door.send_to_within(std::time::Duration::from_secs(20),door.bind.as_str(),"resolute-box:1776","POST","/api/devices",Some(b),"Origin: http://resolute-box:1776\r\n",json!({"action":"password_change","password":PASSWORD,"new_password":new}));
    assert_eq!(status,200,"{changed}");
    let mut closed=Vec::new();
    stream.set_read_timeout(Some(std::time::Duration::from_millis(250))).unwrap();
    let until=std::time::Instant::now()+std::time::Duration::from_secs(5);
    let mut ended=false;
    while std::time::Instant::now()<until {
        let mut bytes=[0u8;1024];
        match stream.read(&mut bytes) {
            Ok(0)=>{ended=true;break;}
            Ok(n)=>closed.extend_from_slice(&bytes[..n]),
            Err(why) if matches!(why.kind(),std::io::ErrorKind::WouldBlock|std::io::ErrorKind::TimedOut|std::io::ErrorKind::Interrupted)=>{}
            Err(why)=>panic!("stale stream read: {why}"),
        }
    }
    assert!(ended,"password change must close the stale unlocked stream within five seconds");
    assert_ne!(door.post("/api/call",Some(a),json!({"type":"version"})).0,200);
    let next:Value=serde_json::from_slice(&std::fs::read(door.fixture.home().join("admin_password.json")).unwrap()).unwrap();
    assert_eq!(next["generation"].as_u64(),Some(first["generation"].as_u64().unwrap()+1));

    let (_,renewed)=door.post("/api/hello",None,json!({"token":a,"launch":control["launch"]}));
    assert_eq!(renewed["password_required"],true,"password change did not relock: {renewed}");
    let a=renewed["token"].as_str().unwrap();
    assert_eq!(door.password(a,"unlock",new).0,200);
    let spare=door.access.spare_launch_token_for(a);
    resolute::daemon::credentials::set_the_password(&door.fixture.home(),"reset horse battery").unwrap();
    let (_,reset)=door.post("/api/hello",None,json!({"token":a,"launch":spare}));
    assert_eq!(reset["password_required"],true,"password reset did not relock: {reset}");
}

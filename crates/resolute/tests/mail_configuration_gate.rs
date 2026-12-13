mod common;

use common::{FakeProvider, Fixture, Reply};
use resolute::daemon::{browser, dashboard};
use resolute::storage::{Layout, perms::Policy};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;

struct MailSurface {
    fixture: Fixture,
    server: dashboard::Server,
    token: String,
}

impl MailSurface {
    fn open(tag: &str) -> Self {
        let fixture = Fixture::new(tag);
        let layout = Layout::at(fixture.home());
        let registry = resolute::daemon::registry::Registry::new(fixture.home(), resolute::daemon::perm::Broker::new());
        let mcp = Arc::new(resolute::mcp::listen::Control::new(registry.clone(), layout.clone(), resolute::mcp::provider::Settings::default(), Policy::default()));
        let stores = Arc::new(resolute::storage::stores::Roots::under_home(&layout));
        stores.ensure().unwrap();
        let launch = browser::mint().unwrap();
        let surface = Arc::new(browser::Surface {
            registry, mcp, stores, policy: Policy::default(),
            access: Arc::new(browser::Access::new(launch.clone(), browser::UNREACHED_GRACE)),
        });
        let token = surface.access.exchange_launch_token(&launch, String::new()).unwrap();
        surface.access.find(&token).unwrap().unlock_this_page();
        let log = Arc::new(resolute::daemon::log::DaemonLog::open(&layout.daemon_log(), false).unwrap());
        let server = dashboard::serve("127.0.0.1", Some(0), log, Some(surface)).unwrap();
        Self { fixture, server, token }
    }

    fn call(&self, body: Value) -> String {
        let body = body.to_string();
        let mut wire = TcpStream::connect(("127.0.0.1", self.server.port)).unwrap();
        wire.set_read_timeout(Some(std::time::Duration::from_secs(3))).unwrap();
        write!(wire, "POST /api/call HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: http://localhost:{port}\r\nX-Resolute-Token: {}\r\nContent-Length: {}\r\n\r\n{body}", self.token, body.len(), port = self.server.port).unwrap();
        let mut reply = String::new();
        wire.read_to_string(&mut reply).unwrap();
        reply
    }

    fn save(&self, key: &str, value: &str, secret: bool) -> String {
        let reply = self.call(json!({"type": if secret { "secret.set" } else { "setting.set" }, "key": key, "value": value}));
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
        reply
    }
}

#[test]
fn the_page_keeps_your_address_and_refuses_every_agent_email_setting() {
    let surface = MailSurface::open("mail-paths");
    let secret = "mail-fixture-credential-alpha";
    let layout = Layout::at(surface.fixture.home());
    surface.save("operator.email", "recipient@example.test", false);
    std::fs::write(layout.secrets(), "unrelated = \"retain-me\"\n").unwrap();
    for (key, value, kind) in [
        ("agent_email.method", "gmail", "setting.set"),
        ("agent_email.address", "account@example.test", "setting.set"),
        ("agent_email.app_password", secret, "secret.set"),
    ] {
        let reply = surface.call(json!({"type": kind, "key": key, "value": value}));
        assert!(
            !reply.contains("\"saved\":true") && reply.contains(key) && reply.contains("no email agent"),
            "`{key}` was accepted with no email agent to use it, or refused without saying why: {reply}"
        );
    }
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(surface.fixture.home().join("mail.json")).unwrap()).unwrap();
    assert_eq!(doc["operator.email"], "recipient@example.test", "the control: your own address was not kept: {doc}");
    assert!(doc.get("agent_email.method").is_none() && doc.get("agent_email.address").is_none(), "{doc}");
    assert!(!std::fs::read_to_string(layout.secrets()).unwrap().contains(secret), "a refused credential reached the secrets file");


}

#[test]
fn mail_credentials_are_refused_on_the_plain_channel_and_redacted_in_a_session() {
    let surface = MailSurface::open("mail-redaction");
    let secret = "mail-fixture-credential-bravo";
    let provider = FakeProvider::start(vec![Reply::text(secret)]);
    surface.fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"sample/model\"\nbase_url = \"{}\"\n", provider.base_url()));
    let refused = surface.call(json!({"type": "setting.set", "key": "agent_email.app_password", "value": secret}));
    assert!(!refused.contains(secret) && !refused.contains("\"saved\":true"), "{refused}");
    assert!(!surface.fixture.home().join("mail.json").exists());
    resolute::config::edit::set_secret(&surface.fixture.home().join("config.toml"), &surface.fixture.home().join("secrets.toml"), "model.api_key", "model.api_key", secret).unwrap();
    let run = surface.fixture.cli(&["run", "--no-setup", "--max-turns", "1", "respond"]);
    assert!(run.ok, "{}", run.all());
    assert!(!run.all().contains(secret), "the credential reached the screen");
    let events = surface.fixture.events();
    assert!(!serde_json::to_string(&events).unwrap().contains(secret), "the credential reached the session log");
    assert!(run.all().contains("REDACTED"), "{}", run.all());
}

#[test]
fn malformed_mail_storage_is_not_overwritten_or_quoted() {
    let surface = MailSurface::open("mail-invalid");
    let path = surface.fixture.home().join("mail.json");
    let before = "{broken-private-content";
    std::fs::write(&path, before).unwrap();
    let reply = surface.call(json!({"type": "setting.set", "key": "operator.email", "value": "recipient@example.test"}));
    assert!(!reply.contains(before) && reply.contains("not valid JSON"), "{reply}");
    assert_eq!(std::fs::read_to_string(path).unwrap(), before);
}

#[test]
fn the_embedded_mail_panel_says_there_is_no_email_agent() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let source = std::fs::read_to_string(root.join("dashboard/src/components/SettingsConfigurations.tsx")).unwrap();
    let bundle = std::str::from_utf8(dashboard::asset_for("/assets/index.js").unwrap().bytes).unwrap();
    for text in [
        "Resolute has no email agent",
        "no mail is sent or read",
    ] {
        assert!(source.contains(text) && bundle.contains(text), "the source and embedded bundle must both contain: {text}");
    }
}

#[test]
fn cli_mail_settings_are_shared_by_every_reader() {
    let surface = MailSurface::open("mail-shared-layer");
    let provider = FakeProvider::start(vec![Reply::text("Ready"), Reply::text("Ready")]);
    surface.fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"sample/model\"\nbase_url = \"{}\"\n", provider.base_url()));
    let first = surface.fixture.cli(&["run", "--no-setup", "--max-turns", "1", "respond"]);
    assert!(first.ok, "{}", first.all());
    let before = serde_json::to_string(&provider.requests()).unwrap();
    assert!(!before.contains("The operator has given an address"));
    {
        let (key, value) = ("operator.email", "recipient@example.test");
        let set = surface.fixture.cli(&["config", "set", key, value]);
        assert!(set.ok, "{}", set.all());
        assert!(set.all().contains(&format!("Written to {}", surface.fixture.home().join("mail.json").display())), "{}", set.all());
        let get = surface.fixture.cli(&["config", "get", key]);
        assert!(get.ok && get.all().trim() == value, "{}", get.all());
        let show = surface.fixture.cli(&["config", "show"]);
        assert!(show.ok && show.all().contains(&format!("{key} =")) && show.all().contains(value), "{}", show.all());
        let panel = surface.call(json!({"type":"settings", "keys":[key]}));
        assert!(panel.starts_with("HTTP/1.1 200") && panel.contains(value), "{panel}");
    }
    let raw = std::fs::read_to_string(surface.fixture.home().join("config.toml")).unwrap();
    assert!(!raw.contains("[operator]") && !raw.contains("[agent_email]"), "{raw}");
    let run = surface.fixture.cli(&["run", "--no-setup", "--max-turns", "1", "respond"]);
    assert!(run.ok, "{}", run.all());
    let request = serde_json::to_string(provider.requests().last().unwrap()).unwrap();
    assert!(request.contains("The operator has given an address"), "{request}");
    let unset = surface.fixture.cli(&["config", "unset", "operator.email"]);
    assert!(unset.ok && unset.all().contains("mail.json"), "{}", unset.all());
    let read = surface.call(json!({"type":"settings", "keys":["operator.email"]}));
    assert!(!read.contains("recipient@example.test"), "{read}");
}

#[test]
fn the_operator_address_and_mail_layer_have_one_precedence() {
    let surface = MailSurface::open("mail-layer-precedence");
    surface.fixture.write_config("[operator]\nemail = \"configured@example.test\"\n");
    let read = surface.call(json!({"type":"settings", "keys":["operator.email"]}));
    assert!(read.contains("configured@example.test"), "{read}");
    surface.save("operator.email", "current@example.test", false);
    let get = surface.fixture.cli(&["config", "get", "operator.email"]);
    assert!(get.ok && get.all().trim() == "current@example.test", "{}", get.all());
    let panel = surface.call(json!({"type":"settings", "keys":["operator.email"]}));
    assert!(panel.contains("current@example.test") && !panel.contains("configured@example.test"), "{panel}");
    let refused = surface.call(json!({"type":"setting.set", "key":"agent_email.incoming_port", "value":"not-a-port"}));
    assert!(!refused.contains("\"saved\":true"), "{refused}");
    let check = surface.fixture.cli(&["config", "check"]);
    assert!(check.ok, "{}", check.all());
}

#[test]
fn invalid_mail_layers_cannot_silently_disappear() {
    let fixture = Fixture::new("mail-layer-invalid");
    const CREDENTIAL: &str = "fixture-password-value";
    for document in [
        format!("{{broken {CREDENTIAL}"),
        format!("{{\"unknown.field\":\"{CREDENTIAL}\"}}"),
        format!("{{\"agent_email.app_password\":\"{CREDENTIAL}\"}}"),
    ] {
        assert!(
            document.contains("fixture-password-value"),
            "this document carries no credential, so asserting one is absent from \
             what is printed proves nothing. The literal is written out here on \
             purpose: a guard built from the same constant as the thing it guards \
             can never fire: {document}"
        );
        std::fs::write(fixture.home().join("mail.json"), &document).unwrap();
        let show = fixture.cli(&["config", "show"]);
        assert!(!show.ok, "{}", show.all());
        assert!(
            !show.all().contains(CREDENTIAL),
            "a mail layer the loader refused printed the value it carried: {}",
            show.all()
        );
    }
}

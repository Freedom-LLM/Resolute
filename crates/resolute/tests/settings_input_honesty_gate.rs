mod common;

use common::{Fixture};
use resolute::daemon::{browser, dashboard};
use resolute::storage::{Layout, perms::Policy};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;

fn panel_refusal(response: &str) -> Option<String> {
    let body = response.split("\r\n\r\n").nth(1)?;
    let parsed: Value = serde_json::from_str(body.trim()).ok()?;
    if let Some(said) = parsed["error"].as_str() {
        return Some(said.to_string());
    }
    parsed["messages"]
        .as_array()?
        .iter()
        .find(|frame| frame["type"] == "error")
        .and_then(|frame| frame["message"].as_str().map(str::to_string))
}

struct InputSurface {
    fixture: Fixture,
    server: dashboard::Server,
    token: String,
}

impl InputSurface {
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
        surface.access.find(&token).expect("the page just signed in").unlock_this_page();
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

}


#[test]
fn unusable_values_are_refused_by_both_writers_without_changing_storage() {
    let surface = InputSurface::open("input-refusal");
    let file = surface.fixture.root.join("ordinary-file");
    std::fs::write(&file, "text").unwrap();
    let mut divergent: Vec<String> = Vec::new();
    let mut silent_about_storage: Vec<String> = Vec::new();
    let mut cases = vec![
        ("stores.notes", file.display().to_string()),
        ("stores.notes", file.join("under-a-file").join("notes").display().to_string()),
        ("stores.automation_results", file.join("child").display().to_string()),
        ("stores.projects", file.join("projects").display().to_string()),
        ("dashboard.bind", "not-an-address".to_string()),
        ("operator.email", "fixture-credential-value".to_string()),
        ("operator.name", "${MISSING_TYPED_REFERENCE}".to_string()),
        ("operator.agent_name", "secrets:missing-fixture".to_string()),
        ("display.follow_the_latest", "TRUE".to_string()),
        ("model.backend", "unknown-provider".to_string()),
        ("default_mode", "absent-mode-fixture".to_string()),
        ("model.base_url", "file:///invalid".to_string()),
        ("providers.custom.base_url", "http://localhost:70000".to_string()),
        ("file_permissions", "0666".to_string()),
        ("model.temperature", "NaN".to_string()),
        ("model.max_tokens", "4294967296".to_string()),
        ("providers.unknown.base_url", "http://localhost:1".to_string()),
        ("daemon.shutdown_grace_secs", " 2 ".to_string()),
        ("model", "text".to_string()),
        ("hooks.builtin.sample", "text".to_string()),
        ("tool_budgets.sample", "text".to_string()),
    ];
    for key in ["operator.email", "operator.name", "model.id"] { cases.push((key, "x".repeat(20000))); }
    for (key, value) in cases {
        let paths = ["config.toml", "mail.json", "secrets.toml"];
        let before: Vec<_> = paths.iter().map(|path| { let file = surface.fixture.home().join(path); (file.try_exists().unwrap(), common::reads::absent_or_read_bytes(&file)) }).collect();
        let cli = surface.fixture.cli(&["config", "set", key, &value]);
        assert!(!cli.ok && cli.all().contains(key), "{key}: {}", cli.all());
        let panel = surface.call(json!({"type":"setting.set", "key":key, "value":value}));
        assert!(
            panel.starts_with("HTTP/1.1 200") || panel.starts_with("HTTP/1.1 400"),
            "{key}: the panel answered with something other than a reply or a \
             refusal: {panel}"
        );
        let refusal = resolute::daemon::settings::write_where_it_belongs(
            &Layout::at(surface.fixture.home()),
            &surface.fixture.home().join("config.toml"),
            key,
            &value,
        )
        .expect_err("the writer must refuse this value");
        let said = panel_refusal(&panel).unwrap_or_else(|| {
            panic!("{key}: the panel carried no refusal at all: {panel}")
        });
        assert!(
            said.contains(key),
            "{key}: the panel refused without naming what it refused: {said}"
        );
        if !said.contains("Nothing was saved") {
            silent_about_storage.push(format!("{key}: {said}"));
        }
        if said != refusal.message() {
            divergent.push(format!("{key}\n    panel:  {said}\n    writer: {}", refusal.message()));
        }
        let after: Vec<_> = paths.iter().map(|path| { let file = surface.fixture.home().join(path); (file.try_exists().unwrap(), common::reads::absent_or_read_bytes(&file)) }).collect();
        assert_eq!(before, after, "refused {key} changed storage");
        println!("REFUSED {key}: CLI and panel; storage unchanged");
    }
    const KNOWN_SILENT: usize = 0;
    assert_eq!(
        silent_about_storage.len(),
        KNOWN_SILENT,
        "a different number of panel refusals leave the operator unable to tell \
         whether anything was written than this gate has been shown. Say that \
         nothing was saved, or move this number deliberately:\n  {}",
        silent_about_storage.join("\n  ")
    );
    const KNOWN_DIVERGENT: usize = 1;
    assert_eq!(
        divergent.len(),
        KNOWN_DIVERGENT,
        "the panel and the writer refuse the same value with different sentences in \
         a different number of cases than this gate has been shown. An operator \
         gets different guidance depending on which surface they used, so a new one \
         must force a decision rather than slip under a count:\n  {}",
        divergent.join("\n  ")
    );
}

#[test]
fn supported_values_round_trip_with_their_type_and_without_coercion() {
    let surface = InputSurface::open("input-accepted");
    let fraction = (1f64 / 4f64).to_string();
    for (key, value) in [("operator.email", "user+tag@example.test"),
        ("model.temperature", fraction.as_str()), ("hooks.builtin.sample", "false"),
        ("tool_budgets.sample", "7"), ("hooks.working_directory", "/"), ("model.max_tokens", "4096"), ("default_mode", "none"), ("operator.agent_name", "$literal")] {
        let cli = surface.fixture.cli(&["config", "set", key, value]);
        assert!(cli.ok, "{key}: {}", cli.all());
        let read = surface.fixture.cli(&["config", "get", key]);
        assert!(read.ok && read.all().trim() == value, "{key}: {}", read.all());
    }
    let config = std::fs::read_to_string(surface.fixture.home().join("config.toml")).unwrap();
    assert!(config.contains(&format!("temperature = {fraction}")) && !config.contains(&format!("temperature = \"{fraction}\"")));
    let oversized = "x".repeat(20000);
    let response = surface.call(json!({"type":"secret.set", "key":"model.api_key", "value":oversized}));
    assert!(response.contains("error") && response.contains("model.api_key"), "{response}");
    assert!(!surface.fixture.home().join("secrets.toml").exists());
    let reference = surface.call(json!({"type":"secret.set", "key":"model.api_key", "value":"secrets:nested-fixture"}));
    assert!(reference.contains("error") && reference.contains("model.api_key"), "{reference}");
    assert!(!surface.fixture.home().join("secrets.toml").exists());
}

#[test]
fn the_scalar_editor_has_a_verdict_for_every_declared_field() {
    fn walk(fields: &'static [resolute::config::schema::Field], prefix: &str, count: &mut usize) {
        use resolute::config::schema::Ty;
        for field in fields {
            let key = if prefix.is_empty() { field.key.to_string() } else { format!("{prefix}.{}", field.key) };
            if let Ty::Table(fields) = &field.ty { walk(fields, &key, count); continue; }
            let (key, ty) = match &field.ty { Ty::MapOf(inner) => (format!("{key}.sample"), *inner), ty => (key, ty) };
            let result = resolute::daemon::settings::validate_setting_write(std::path::Path::new("/nonexistent-home"), &key, "invalid scalar");
            if !matches!(ty, Ty::Str) { assert!(result.is_err(), "{key} accepted a value outside {}", resolute::config::schema::constraint(ty)); }
            println!("FIELD {key} | {} | {}", resolute::config::schema::constraint(ty), if result.is_ok() { "accepts literal text within the common limits" } else { "refuses invalid input aloud before writing" });
            *count += 1;
        }
    }
    let mut count = 0;
    walk(resolute::config::schema::ROOT, "", &mut count);
    assert!(matches!(resolute::daemon::settings_input::scalar_setting_type("hooks.working_directory"), Some(resolute::config::schema::Ty::Str)));
    assert!(resolute::daemon::settings::validate_setting_write(std::path::Path::new("/nonexistent-home"), "hooks.working_directory", "/").is_ok());
    let declared = 188;
    assert_eq!(
        count, declared,
        "the schema declares a different number of scalar fields than this gate has \
         a verdict for. A newly declared field must force a decision here rather \
         than slip under a floor: add it to the editor or say why it needs no \
         verdict, then move this number."
    );
}

#[test]
fn provider_selection_keeps_the_fields_it_marks_saved_and_detaches_an_unrelated_key() {
    let fixture = Fixture::new("provider-choice-fields");
    fixture.write_config("[model]\nbackend = \"custom\"\napi_key = \"previous-fixture-credential\"\n");
    let layout = Layout::at(fixture.home());
    let answer = resolute::daemon::models::keep_the_choice(&layout, None, "openai", "http://127.0.0.1:1/v1", "").unwrap();
    assert_eq!(answer["chosen"], "openai");
    let read = fixture.cli(&["config", "get", "providers.openai.base_url"]);
    assert!(read.ok && read.all().contains("http://127.0.0.1:1/v1"), "{}", read.all());
    let raw = std::fs::read_to_string(layout.config()).unwrap();
    assert!(!raw.contains("previous-fixture-credential"), "the previous provider credential is still selected");
    resolute::daemon::models::keep_the_choice(&layout, None, "openai", "http://127.0.0.1:1/v1", "new-fixture-credential").unwrap();
    let config = resolute::config::load(&resolute::config::load::Paths { system_dir: fixture.root.join("system"), user_dir: fixture.home(), project_dir: fixture.project() }).unwrap();
    assert_eq!(config.get("providers.openai.api_key").unwrap().node.as_str(), Some("new-fixture-credential"));
    assert!(config.get("model.api_key").is_none() && config.get("model.backend").is_none(), "saving a provider connection left a default model with no id holding its key");
    let raw = std::fs::read_to_string(layout.config()).unwrap();
    assert!(!raw.contains("new-fixture-credential"));
}

#[path = "common/processes.rs"]
mod processes;
#[path = "common/reads.rs"]
mod reads;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::sync::Arc;

fn page_case(name: &str) {
    page_case_with(name, &[]);
}

fn page_case_with(name: &str, env: &[(&str, &str)]) {
    harness_case("dashboard/tests/settings-save.cjs", name, env);
}

fn harness_case(harness: &str, name: &str, env: &[(&str, &str)]) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors().nth(2).expect("the repository root");
    let compiler = root.join("dashboard/node_modules/typescript");
    assert!(
        compiler.is_dir(),
        "{} is not there, and the page harness compiles the page with it. \
         crates/resolute/ops/build-dashboard.sh installs what the page needs.",
        compiler.display()
    );
    let held = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "600", "node", harness, name])
            .current_dir(root).envs(env.iter().copied()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("the settings behavior harness starts"),
    );
    let output = held.output().expect("the settings behavior harness finishes");
    assert!(output.status.success(), "{name}: {}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    println!("{}", String::from_utf8_lossy(&output.stdout));
}

#[test]
fn a_saved_provider_takes_a_model_by_id_even_when_its_list_cannot_be_read() {
    harness_case("dashboard/tests/provider-add-paths.cjs", "savedproviderid", &[]);
}

#[test]
fn models_adds_under_any_configured_provider_the_daemon_lists() {
    harness_case("dashboard/tests/provider-add-paths.cjs", "anyconfiguredprovider", &[]);
}

#[test]
fn a_save_writes_only_changed_values_and_retains_successful_baselines() {
    page_case("deltas");
}

#[test]
fn saving_provider_fields_never_selects_the_provider() {
    page_case("provider");
}

#[test]
fn a_setting_changed_elsewhere_since_it_was_read_is_named_and_not_written_over() {
    page_case("underneath");
}

#[test]
fn the_footer_and_save_dispatch_agree_on_pending_changes() {
    page_case("footer");
}

#[test]
fn every_settings_field_the_page_can_write_has_a_durable_destination() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors().nth(2).expect("the repository root");
    let pattern = regex::Regex::new(r"'((?:operator|display|stores|schedule|agent_email|platforms|context_management|limits)\.[a-z_.]+)'").expect("the field pattern");
    let mut keys = std::collections::BTreeSet::new();
    for file in ["SettingsGeneral.tsx", "SettingsConfigurations.tsx", "SettingsLimits.tsx"] {
        let text = reads::must_read(&root.join("dashboard/src/components").join(file));
        for capture in pattern.captures_iter(&text) {
            keys.insert(capture[1].to_string());
        }
    }
    assert!(keys.len() >= 16, "the inventory must cover all settings panels");
    for provider in resolute::cli::providers::PROVIDERS {
        keys.insert(format!("providers.{}.base_url", provider.key));
        if provider.needs_key {
            keys.insert(format!("providers.{}.api_key", provider.key));
        }
    }
    for key in &keys {
        let declared = resolute::config::schema::is_declared(key) || resolute::daemon::mail_config::accepts_mail_field(key);
        println!("page field: {key} | daemon declared: {declared} | choices: {:?}", resolute::config::schema::choices(key));
        assert!(declared, "the page must not save a field the daemon drops: {key}");
    }
    println!("field inventory: {} declared page fields", keys.len());
}

fn surface(name: &str, before: &str) -> (resolute::storage::Layout, impl Fn(&str, &str, serde_json::Value) -> String) {
    let home = resolute::storage::scratch::root().join(format!("settings-save-{name}-{}-{:?}", std::process::id(), std::thread::current().id()));
    std::fs::create_dir_all(&home).expect("a home for the surface");
    processes::scratch_until_thread_exit(home.clone());
    let layout = resolute::storage::Layout::at(&home);
    std::fs::write(layout.config(), before).expect("the existing model configuration");
    let registry = resolute::daemon::registry::Registry::new(home.clone(), resolute::daemon::perm::Broker::new());
    let mcp = Arc::new(resolute::mcp::listen::Control::new(registry.clone(), layout.clone(), resolute::mcp::provider::Settings::default(), resolute::storage::perms::Policy::default()));
    let stores = Arc::new(resolute::storage::stores::Roots::under_home(&layout));
    stores.ensure().expect("the stores");
    let launch = resolute::daemon::browser::mint().expect("a launch token");
    let surface = Arc::new(resolute::daemon::browser::Surface {
        registry, mcp, stores, policy: resolute::storage::perms::Policy::default(),
        access: Arc::new(resolute::daemon::browser::Access::new(launch.clone(), resolute::daemon::browser::UNREACHED_GRACE)),
    });
    let token = surface.access.exchange_launch_token(&launch, String::new()).expect("an authorized browser");
    surface.access.find(&token).expect("the page just signed in").unlock_this_page();
    let log = Arc::new(resolute::daemon::log::DaemonLog::open(&home.join("daemon.log"), false).expect("a log"));
    let server = resolute::daemon::dashboard::serve("127.0.0.1", Some(0), log, Some(surface)).expect("the dashboard listens");
    let request = move |kind: &str, key: &str, value: serde_json::Value| {
        let server = &server;
        let field = if kind == "setting.set_list" { "values" } else { "value" };
        let body = serde_json::json!({"type":kind, "key":key, field:value}).to_string();
        let mut stream = TcpStream::connect(("127.0.0.1", server.port)).expect("connect");
        stream.set_read_timeout(Some(std::time::Duration::from_secs(3))).expect("a bounded read");
        write!(stream, "POST /api/call HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://localhost:{port}\r\nX-Resolute-Token: {token}\r\nContent-Length: {length}\r\n\r\n{body}", port = server.port, length = body.len()).expect("send the request");
        let mut response = String::new();
        stream.read_to_string(&mut response).expect("read the response");
        println!("request: {body}\nresponse: {response}");
        response
    };
    (layout, request)
}

#[test]
fn an_invalid_endpoint_is_refused_before_any_configuration_write() {
    let before = "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1/v1\"\n";
    let (layout, request) = surface("endpoint", before);
    for key in ["model.base_url", "providers.custom.base_url"] {
        for value in [serde_json::json!("not a URL"), serde_json::json!("ftp://127.0.0.1/"), serde_json::json!(42)] {
            let response = request("setting.set", key, value);
            assert!(response.starts_with("HTTP/1.1 400"), "{response}");
            assert!(response.contains(key) && response.contains("Nothing was saved"), "{response}");
            assert_eq!(reads::must_read(&layout.config()), before, "a refused value must leave every byte alone");
        }
    }
    let response = request("setting.set", "providers.custom.base_url", serde_json::json!("http://127.0.0.1:2/v1"));
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let after = reads::must_read(&layout.config());
    assert!(after.contains("backend = \"custom\"") && after.contains("base_url = \"http://127.0.0.1:1/v1\""), "{after}");
    assert!(after.contains("[providers.custom]") && after.contains("http://127.0.0.1:2/v1"), "{after}");
}

#[test]
fn save_stores_an_endpoint_typed_for_a_provider_the_operator_added_without_selecting_it() {
    page_case("ownSave");
    let before = "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1/v1\"\napi_key = \"the-active-key\"\n\n[providers.groq]\nlabel = \"Groq\"\nadapter = \"openai_compat\"\nbase_url = \"http://127.0.0.1:3/v1\"\n";
    let (layout, request) = surface("own-endpoint", before);
    let field = |text: &str, table: &str, key: &str| -> Option<String> {
        let held: toml_edit::DocumentMut = text.parse().expect("the configuration parses");
        held.get(table).and_then(|item| item.get(key)).and_then(|item| item.as_str()).map(str::to_string)
    };
    let refused = request("setting.set", "providers.nosuch.base_url", serde_json::json!("http://127.0.0.1:5/v1"));
    assert!(refused.contains("\"type\":\"error\"") && refused.contains("Nothing was saved"), "an endpoint for a provider nobody added was saved under its name: {refused}");
    assert_eq!(reads::must_read(&layout.config()), before, "a refused endpoint changed the configuration");
    let saved = request("setting.set", "providers.groq.base_url", serde_json::json!("http://127.0.0.1:4/v1"));
    assert!(saved.starts_with("HTTP/1.1 200") && !saved.contains("\"type\":\"error\""), "the endpoint of a provider the operator added cannot be saved the way a built-in one's is: {saved}");
    let after = reads::must_read(&layout.config());
    let groq: toml_edit::DocumentMut = after.parse().expect("the configuration parses");
    assert_eq!(groq.get("providers").and_then(|p| p.get("groq")).and_then(|g| g.get("base_url")).and_then(|v| v.as_str()), Some("http://127.0.0.1:4/v1"), "providers.groq.base_url does not hold the endpoint saved: {after}");
    for key in ["backend", "base_url", "api_key", "id"] {
        assert_eq!(field(&after, "model", key), field(before, "model", key), "saving an added provider's endpoint changed model.{key}: {after}");
    }
}

#[test]
fn selecting_a_provider_announces_the_actual_change() { page_case("selection"); }

#[test]
fn an_in_flight_write_cannot_be_described_as_no_changes() { page_case("inFlight"); }

#[test]
fn the_chat_window_carries_no_backend_check() { page_case("backend"); }

#[test]
fn a_calendar_draft_is_not_silently_changed_into_another_time() { page_case("calendar"); }

#[test]
fn the_month_heading_opens_a_month_and_year_picker() { page_case("calendarPicker"); }

#[test]
fn the_platforms_settings_say_a_bot_token_no_agent_answers() { page_case("unanswered"); }

#[test]
fn a_provider_not_on_the_list_is_configured_from_the_page() { page_case("yourOwn"); }

#[test]
fn an_automation_saves_only_the_schedule_currently_typed() { page_case("automationSchedule"); }

#[test]
fn a_stub_a_component_has_outgrown_is_refused_by_name_at_load() {
    page_case("stubs");
}

#[test]
fn a_save_that_waits_for_a_daemon_restart_says_so_beside_its_field_and_one_that_applies_at_once_does_not() {
    let (_, request) = surface("restart", "");
    let mut replies = serde_json::Map::new();
    for (key, value) in [("daemon.log_level", "debug"), ("operator.name", "ops")] {
        let response = request("setting.set", key, serde_json::json!(value));
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        let body = response.split_once("\r\n\r\n").map(|(_, body)| body).unwrap_or("");
        let frame: serde_json::Value = serde_json::from_str(body).expect("a reply the page can read");
        let data = frame["messages"].as_array().into_iter().flatten()
            .find(|message| message["type"] == "reply").map(|message| message["data"].clone())
            .unwrap_or(serde_json::Value::Null);
        assert!(data.get("daemon_restart").is_some_and(serde_json::Value::is_boolean), "{key}: {frame}");
        replies.insert(key.to_string(), data);
    }
    page_case_with("restartNotice", &[("RESOLUTE_SAVE_REPLIES", &serde_json::Value::Object(replies).to_string())]);
}

#[test]
fn a_bot_token_saved_on_the_page_says_it_waits_for_a_daemon_restart() {
    let (_, request) = surface("secret-restart", "");
    let response = request("secret.set", "platforms.telegram.token", serde_json::json!("123456:a-token-for-this-gate"));
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let body = response.split_once("\r\n\r\n").map(|(_, body)| body).unwrap_or("");
    let frame: serde_json::Value = serde_json::from_str(body).expect("a reply the page can read");
    let data = frame["messages"].as_array().into_iter().flatten()
        .find(|message| message["type"] == "reply").map(|message| message["data"].clone())
        .unwrap_or(serde_json::Value::Null);
    assert_eq!(data.get("daemon_restart"), Some(&serde_json::Value::Bool(true)), "{frame}");
    let replies = serde_json::json!({ "platforms.telegram.token": data });
    page_case_with("secretRestart", &[("RESOLUTE_SECRET_REPLIES", &replies.to_string())]);
}

#[test]
fn the_chat_box_keeps_a_thin_line_and_faint_glow_in_the_color_picked_in_settings() { page_case("colors"); }

#[test]
fn platform_list_saves_write_arrays_and_refuse_bad_elements_without_writing() {
    let (layout, request) = surface("platform-list", "[operator]\nname = \"operator\"\n");
    for key in ["platforms.allowed_chat_ids", "platforms.allowed_user_ids"] {
        let response = request("setting.set_list", key, serde_json::json!(["room", "-42"]));
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.contains("daemon_restart"), "{response}");
        let doc = reads::must_read(&layout.config()).parse::<toml_edit::DocumentMut>().unwrap();
        let leaf = key.rsplit('.').next().unwrap();
        let array = doc["platforms"][leaf].as_array().unwrap();
        assert_eq!(array.get(0).and_then(toml_edit::Value::as_str), Some("room"));
        assert_eq!(array.get(1).and_then(toml_edit::Value::as_str), Some("-42"));
        let before = reads::must_read(&layout.config());
        for bad in [serde_json::json!(42), serde_json::json!(false), serde_json::json!(null)] {
            let response = request("setting.set_list", key, serde_json::json!(["room", bad]));
            assert!(response.contains("\"type\":\"error\""), "{response}");
            assert!(response.contains(&bad.to_string()), "{response}");
            assert_eq!(reads::must_read(&layout.config()), before);
        }
        let response = request("setting.set_list", key, serde_json::json!([]));
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        let doc = reads::must_read(&layout.config()).parse::<toml_edit::DocumentMut>().unwrap();
        assert!(doc["platforms"][leaf].as_array().unwrap().is_empty());
    }
    let before = reads::must_read(&layout.config());
    let response = request("setting.set_list", "operator.name", serde_json::json!(["room"]));
    assert!(response.contains("\"type\":\"error\"") && response.contains("operator.name"), "{response}");
    assert_eq!(reads::must_read(&layout.config()), before);
}

#[test]
fn restart_needing_saves_schedule_and_live_settings_do_not() {
    let (_, request) = surface("scheduled-restart", "");
    for (kind, key, value, needs_restart) in [
        ("setting.set", "daemon.log_level", serde_json::json!("debug"), true),
        ("secret.set", "platforms.telegram.token", serde_json::json!("123456:gate-token"), true),
        ("setting.set_list", "platforms.allowed_chat_ids", serde_json::json!(["room"]), true),
        ("setting.set", "operator.name", serde_json::json!("operator"), false),
    ] {
        let response = request(kind, key, value);
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        let frame: serde_json::Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
        let data = &frame["messages"].as_array().unwrap().iter().find(|message| message["type"] == "reply").unwrap()["data"];
        assert_eq!(data["daemon_restart"], needs_restart, "{frame}");
        if needs_restart {
            assert_eq!(data["restart"]["state"], "scheduled", "{frame}");
            assert!(data["restart"]["at"].as_u64().is_some(), "{frame}");
            assert!(data["restart"]["waiting_for"].as_array().unwrap().is_empty());
        } else {
            assert!(data.get("restart").is_none(), "{frame}");
        }
    }
}

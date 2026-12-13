mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use common::{FakeProvider, Fixture, MODEL_ID};
use serde_json::json;

fn terminal_turns(fixture: &Fixture, expected: &str) -> String {
    use std::io::Write;
    let _daemon = fixture.start_daemon();
    let (leader, follower) = common::terminal::a_terminal();
    let mut child = common::processes::Owned::adopt(std::process::Command::new(common::BIN)
        .args(["run", "--no-setup"])
        .current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home()).env("TERM", "xterm")
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::from(follower.try_clone().unwrap()))
        .stderr(std::process::Stdio::from(follower)).spawn().unwrap());
    let mut keyboard = child.take_stdin().unwrap();
    keyboard.write_all(b"hello\nand again\n").unwrap();
    let mut shown = common::terminal::Screen::on(leader);
    assert!(shown.wait_for("Second answer.", std::time::Duration::from_secs(25)), "{}", shown.said);
    assert!(shown.wait_for(expected, std::time::Duration::from_secs(25)), "{}", shown.said);
    child.kill_hard();
    shown.said
}

fn config(fixture: &Fixture, server: &FakeProvider, backend: &str, window: Option<u32>) -> resolute::config::Config {
    fixture.write_config(&format!("[model]\nbackend = {backend:?}\nid = {MODEL_ID:?}\nbase_url = {:?}\n{}", server.base_url(), window.map(|n| format!("context_length = {n}\n")).unwrap_or_default()));
    resolute::config::load(&resolute::config::load::Paths {
        system_dir: fixture.root.join("no-system"),
        user_dir: fixture.home(),
        project_dir: fixture.project().join(".resolute"),
    }).unwrap()
}

fn installed(fixture: &Fixture, backend: &str, window: u32) -> Vec<resolute::gateway::store::Entry> {
    let adapter = if backend == "llamacpp" { "llama_cpp" } else { "openai_compat" };
    let body = format!(r#"[model]
id = {MODEL_ID:?}
name = "A model"
backend = {adapter:?}
license_class = "own"
[connection]
config_key = {backend:?}
[context]
window = {window}
[capabilities]
instruction_tier = "medium"
"#);
    vec![resolute::gateway::store::Entry { manifest: resolute::gateway::manifest::parse("model", &body).unwrap().0, dir: fixture.root.join("model") }]
}

fn metadata(server: &FakeProvider, backend: &str, window: u32) {
    let (path, body) = match backend {
        "ollama" | "custom" => ("/api/ps", json!({"models":[{"name":"other/model","context_length":64},{"model":MODEL_ID,"context_length":window}]})),
        "llamacpp" => ("/props", json!({"default_generation_settings":{"n_ctx":window}})),
        "vllm" => ("/v1/models", json!({"data":[{"id":"other/model","max_model_len":64},{"id":MODEL_ID,"max_model_len":window}]})),
        _ => unreachable!(),
    };
    server.metadata(path, body, None);
}

fn runtime_window(backend: &str) {
    let fixture = Fixture::new(backend);
    let server = FakeProvider::start(vec![]);
    metadata(&server, backend, 1024);
    let cfg = config(&fixture, &server, backend, Some(8192));
    assert_eq!(resolute::cli::agent::window_for(Some(MODEL_ID), Some(&cfg), &installed(&fixture, backend, 4096)), 1024, "{backend} ignored the loaded server window");
    assert!(!server.metadata_requests().is_empty(), "{backend} was never asked");
    assert!(server.requests().is_empty(), "a metadata read consumed a completion");
}

#[test]
fn ollama_reports_the_loaded_window_of_the_model_that_is_serving() { runtime_window("ollama"); }

#[test]
fn llama_reports_the_window_of_the_model_that_is_serving() { runtime_window("llamacpp"); }

#[test]
fn vllm_reports_the_window_of_the_model_that_is_serving() { runtime_window("vllm"); }

#[test]
fn the_smallest_configured_manifest_or_server_window_wins() {
    for (configured, manifest, reported, expected) in [(1024, 4096, 8192, 1024), (8192, 2048, 4096, 2048), (8192, 4096, 1024, 1024)] {
        let fixture = Fixture::new("window-order");
        let server = FakeProvider::start(vec![]);
        metadata(&server, "ollama", reported);
        let cfg = config(&fixture, &server, "ollama", Some(configured));
        assert_eq!(resolute::cli::agent::window_for(Some(MODEL_ID), Some(&cfg), &installed(&fixture, "ollama", manifest)), expected, "configured={configured} manifest={manifest} reported={reported}");
    }
}

#[test]
fn an_unloaded_models_architecture_limit_is_only_an_upper_bound() {
    let fixture = Fixture::new("unloaded-window");
    let server = FakeProvider::start(vec![]);
    server.metadata("/api/ps", json!({"models":[]}), None);
    server.metadata("/api/show", json!({"model_info":{"general.architecture":"sample","sample.context_length":131072}}), None);
    let cfg = config(&fixture, &server, "ollama", Some(65536));
    assert_eq!(resolute::cli::agent::window_for(Some(MODEL_ID), Some(&cfg), &installed(&fixture, "ollama", 65536)), 32768, "an unloaded architecture limit was mistaken for a loaded window");
    assert!(server.metadata_requests().iter().any(|(path, body)| path.starts_with("POST /api/show ") && body["model"] == MODEL_ID));
}

#[test]
fn an_unknown_server_window_never_erases_a_known_bound() {
    for body in [json!({"models":[{"name":"other/model","context_length":64}]}), json!({"models":[{"name":MODEL_ID,"context_length":0}]}), json!({"models":[{"name":MODEL_ID,"context_length":"unreadable"}]})] {
        let fixture = Fixture::new("unknown-window");
        let server = FakeProvider::start(vec![]);
        server.metadata("/api/ps", body, None);
        let cfg = config(&fixture, &server, "ollama", Some(8192));
        assert_eq!(resolute::cli::agent::window_for(Some(MODEL_ID), Some(&cfg), &[]), 8192);
        assert_eq!(resolute::cli::agent::window_for(None, Some(&cfg), &[]), 0);
        let unknown = config(&fixture, &server, "ollama", None);
        assert_eq!(resolute::cli::agent::window_for(Some(MODEL_ID), Some(&unknown), &[]), 0);
    }
}

struct NoOllama;
impl resolute::setup::model::OllamaSource for NoOllama {
    fn installed_models(&self) -> Option<Vec<String>> { None }
}

#[test]
fn setup_uses_the_llama_server_report_instead_of_an_assumption() {
    let server = FakeProvider::start(vec![]);
    metadata(&server, "llamacpp", 1024);
    let url = server.base_url();
    let mut prompt = resolute::setup::prompt::Scripted::new(&["local", "llamacpp", &url, "1"]);
    let step = resolute::setup::model::run(&mut prompt, &mut resolute::setup::model::LiveProbe, &NoOllama).unwrap();
    let resolute::setup::model::Step1::Configured(config) = step else { panic!("setup did not configure the fake server") };
    assert_eq!(config.context_length, Some(1024), "{}", prompt.output());
    assert!(!prompt.output().contains("assumed"));
}

#[test]
fn a_metadata_deadline_preserves_the_known_bound_without_waiting_for_the_peer() {
    let fixture = Fixture::new("window-deadline");
    let server = FakeProvider::start_concurrent(vec![], std::time::Duration::from_secs(5));
    metadata(&server, "ollama", 1024);
    let cfg = config(&fixture, &server, "ollama", Some(8192));
    assert_eq!(resolute::cli::agent::window_for(Some(MODEL_ID), Some(&cfg), &[]), 8192);
    assert!(!server.metadata_requests().is_empty(), "no metadata read was attempted");
}

#[test]
fn a_child_caller_already_in_an_async_runtime_can_read_the_server_window() {
    let fixture = Fixture::new("nested-window");
    let server = FakeProvider::start(vec![]);
    metadata(&server, "ollama", 1024);
    let cfg = config(&fixture, &server, "ollama", Some(8192));
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let window = runtime.block_on(async { resolute::cli::agent::window_for(Some(MODEL_ID), Some(&cfg), &[]) });
    assert_eq!(window, 1024);
}

#[test]
fn an_oversized_metadata_reply_cannot_remove_the_known_bound() {
    let fixture = Fixture::new("large-window-reply");
    let server = FakeProvider::start(vec![]);
    server.metadata("/api/ps", json!({"models":[{"name":MODEL_ID,"context_length":1024}],"padding":"x".repeat(16 * 1024 * 1024)}), None);
    let cfg = config(&fixture, &server, "ollama", Some(8192));
    assert_eq!(resolute::cli::agent::window_for(Some(MODEL_ID), Some(&cfg), &[]), 8192);
    assert!(!server.metadata_requests().is_empty());
}

#[test]
fn a_model_switch_reads_that_models_connection_and_not_the_previous_ones() {
    let fixture = Fixture::new("switched-window");
    let first = FakeProvider::start(vec![]);
    let second = FakeProvider::start(vec![]);
    metadata(&first, "ollama", 64);
    second.metadata("/api/ps", json!({"models":[{"name":"other/model","context_length":2048}]}), None);
    let _ = config(&fixture, &first, "ollama", Some(8192));
    let mut body = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
    body.push_str(&format!("\n[providers.local_runtime]\nbase_url = {:?}\n", second.base_url()));
    fixture.write_config(&body);
    let cfg = resolute::config::load(&resolute::config::load::Paths { system_dir: fixture.root.join("no-system"), user_dir: fixture.home(), project_dir: fixture.project().join(".resolute") }).unwrap();
    let mut entries = installed(&fixture, "vllm", 4096);
    entries[0].manifest.id = "other/model".to_string();
    entries[0].manifest.config_key = "local_runtime".to_string();
    assert_eq!(resolute::cli::agent::window_for(Some("other/model"), Some(&cfg), &entries), 2048);
    assert!(first.metadata_requests().is_empty(), "the previous model's server was read");
    assert!(second.metadata_requests().iter().any(|(path, _)| path.starts_with("GET /api/ps ")));
}

#[test]
fn the_loaded_window_is_read_after_the_first_response_before_another_send() {
    let fixture = Fixture::new("loaded-after-answer");
    let server = FakeProvider::start(vec![common::Reply::text("First answer."), common::Reply::text("Should not be reached.")]);
    server.metadata("/api/ps", json!({"models":[]}), Some(json!({"models":[{"name":MODEL_ID,"context_length":1024}]})));
    server.metadata("/api/show", json!({"model_info":{"general.architecture":"sample","sample.context_length":131072}}), None);
    let _ = config(&fixture, &server, "ollama", Some(65536));
    let result = fixture.cli_stdin(&["run", "--no-setup"], "hello\nand again\n");
    let said = result.all();
    assert!(said.contains("First answer."), "the first request never completed: {said}");
    assert_eq!(server.requests().iter().filter(|request| request.to_string().contains("and again")).count(), 0, "the second request ignored the newly loaded window: {said}");
    assert!(said.contains("was not sent"), "the smaller window was not explained: {said}");
    assert!(server.metadata_requests().iter().filter(|(path, _)| path.starts_with("GET /api/ps ")).count() >= 2);
}

#[test]
fn a_loaded_report_can_replace_the_temporary_unloaded_cap() {
    let fixture = Fixture::new("larger-loaded-window");
    let server = FakeProvider::start(vec![common::Reply::text("First answer."), common::Reply::text("Second answer.")]);
    server.metadata("/api/ps", json!({"models":[]}), Some(json!({"models":[{"name":MODEL_ID,"context_length":65536}]})));
    server.metadata("/api/show", json!({"model_info":{"general.architecture":"sample","sample.context_length":131072}}), None);
    let _ = config(&fixture, &server, "ollama", Some(131072));
    let said = terminal_turns(&fixture, "/65.5K");
    assert!(said.contains("First answer."), "the first request never completed: {said}");
    assert!(said.contains("Second answer."), "the second request never completed: {said}");
    assert!(said.contains("/65.5K"), "the measured loaded window never replaced the temporary cap: {said}");
}

#[test]
fn a_failed_refresh_cannot_widen_a_previously_measured_window() {
    let fixture = Fixture::new("failed-window-refresh");
    let server = FakeProvider::start(vec![common::Reply::text("First answer."), common::Reply::text("Second answer.")]);
    server.metadata("/api/ps", json!({"models":[{"name":MODEL_ID,"context_length":32768}]}), Some(json!({"models":null})));
    let _ = config(&fixture, &server, "ollama", Some(131072));
    let said = terminal_turns(&fixture, "120/32.8K");
    assert!(said.contains("First answer."), "the first request never completed: {said}");
    assert!(said.contains("Second answer."), "the second request never completed: {said}");
    assert!(said.contains("120/32.8K") && !said.contains("120/131K"), "a failed refresh discarded the measured bound: {said}");
    assert!(server.metadata_requests().iter().filter(|(path, _)| path.starts_with("GET /api/ps ")).count() >= 2);
}

#[test]
fn a_custom_compatible_connection_can_report_its_loaded_window() { runtime_window("custom"); }

#[test]
fn a_fallback_is_held_to_its_servers_window_before_it_is_asked() {
    let fixture = Fixture::new("fallback-runtime-window");
    let primary = FakeProvider::start(vec![common::Reply::failure(404, "no such model")]);
    let backup = FakeProvider::start(vec![common::Reply::text("Should not be reached.")]);
    backup.metadata("/api/ps", json!({"models":[{"name":"backup/model","context_length":1024}]}), None);
    for (id, key, chain) in [("primary/model", "dead", "[\"backup/model\"]"), ("backup/model", "alive", "[]")] {
        let dir = fixture.home().join("models").join(id.replace('/', "-"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.toml"), format!(r#"[model]
id = {id:?}
name = {id:?}
backend = "openai_compat"
license_class = "own"
[connection]
config_key = {key:?}
[context]
window = 65536
[capabilities]
instruction_tier = "high"
[fallback]
chain = {chain}
"#)).unwrap();
    }
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"primary/model\"\nbase_url = {:?}\ncontext_length = 65536\n[providers.dead]\nbase_url = {:?}\n[providers.alive]\nbase_url = {:?}\n", primary.base_url(), primary.base_url(), backup.base_url()));
    let output = common::processes::Owned::adopt(std::process::Command::new(common::BIN)
        .args(["run", common::ANSWERS_ON_STDIN, "--no-setup", "hello"])
        .current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home()).env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped())
        .spawn().unwrap()).output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(!primary.requests().is_empty(), "the primary was never asked: {said}");
    assert!(backup.requests().is_empty(), "the fallback ignored its loaded server window: {said}");
    assert!(backup.metadata_requests().iter().any(|(path, _)| path.starts_with("GET /api/ps ")), "the fallback server was never read: {said}");
    assert!(said.contains("was not sent"), "the smaller fallback window was not explained: {said}");
}

#[test]
fn an_untagged_model_uses_its_loaded_latest_window() {
    let fixture = Fixture::new("untagged-loaded-window");
    let server = FakeProvider::start(vec![]);
    server.metadata("/api/ps", json!({"models":[{"name":"test-model:latest","context_length":1024}]}), None);
    server.metadata("/api/show", json!({"model_info":{"general.architecture":"sample","sample.context_length":131072}}), None);
    let _ = config(&fixture, &server, "ollama", Some(8192));
    let mut body = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
    body = body.replace(MODEL_ID, "test-model");
    fixture.write_config(&body);
    let cfg = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    assert_eq!(resolute::cli::agent::window_for(Some("test-model"), Some(&cfg), &[]), 1024);
    assert!(!server.metadata_requests().iter().any(|(path, _)| path.starts_with("POST /api/show ")));
}

#[test]
fn a_session_refreshes_the_window_after_its_first_response_once() {
    let fixture = Fixture::new("one-window-refresh");
    let server = FakeProvider::start(vec![common::Reply::text("First."), common::Reply::text("Second."), common::Reply::text("Third.")]);
    metadata(&server, "ollama", 65536);
    let _ = config(&fixture, &server, "ollama", Some(131072));
    let said = fixture.cli_stdin(&["run", "--no-setup"], "hello\nand again\nonce more\n").all();
    assert!(said.contains("Third."), "{said}");
    assert_eq!(server.requests().len(), 3, "{said}");
    let reads = server.metadata_requests().iter().filter(|(path, _)| path.starts_with("GET /api/ps ")).count();
    assert_eq!(reads, 2, "the window was read again after a later turn: {reads}");
}

#[test]
fn the_fallback_window_row_uses_the_binary_this_build_produced() {
    let source = include_str!("the_server_window_bounds_the_session_gate.rs");
    let block = source.split("fn a_fallback_is_held_to_its_servers_window_before_it_is_asked()").nth(1).unwrap().split("#[test]").next().unwrap();
    assert!(!block.contains("var_os("), "the fallback row accepts a different binary");
    assert!(block.contains("Command::new(common::BIN)"));
}

#[test]
fn the_deadline_row_checks_the_held_bound_without_a_wall_clock_margin() {
    let source = include_str!("the_server_window_bounds_the_session_gate.rs");
    let block = source.split("fn a_metadata_deadline_preserves_the_known_bound_without_waiting_for_the_peer()").nth(1).unwrap().split("#[test]").next().unwrap();
    assert!(!block.contains("elapsed()"), "the row has a load-dependent wall-clock margin");
    assert!(block.contains("8192"));
}

#[test]
fn a_registry_port_does_not_make_an_untagged_model_tagged() {
    let fixture = Fixture::new("registry-loaded-window");
    let server = FakeProvider::start(vec![]);
    server.metadata("/api/ps", json!({"models":[{"model":"registry:5000/test-model:latest","context_length":1024}]}), None);
    let _ = config(&fixture, &server, "ollama", Some(8192));
    let body = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap().replace(MODEL_ID, "registry:5000/test-model");
    fixture.write_config(&body);
    let cfg = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    assert_eq!(resolute::cli::agent::window_for(Some("registry:5000/test-model"), Some(&cfg), &[]), 1024);
}

#[test]
fn an_explicit_tag_never_uses_the_latest_tags_loaded_window() {
    let fixture = Fixture::new("explicit-tag-window");
    let server = FakeProvider::start(vec![]);
    server.metadata("/api/ps", json!({"models":[{"name":"test-model:latest","context_length":1024}]}), None);
    let _ = config(&fixture, &server, "ollama", Some(8192));
    let body = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap().replace(MODEL_ID, "test-model:preview");
    fixture.write_config(&body);
    let cfg = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    assert_eq!(resolute::cli::agent::window_for(Some("test-model:preview"), Some(&cfg), &[]), 8192);
}

#[test]
fn fallback_guard_a_configured_local_model_keeps_its_explicit_window() {
    let fixture = Fixture::new("configured-fallback-window");
    let primary = FakeProvider::start(vec![common::Reply::failure(404, "no such model")]);
    let backup = FakeProvider::start(vec![common::Reply::text("This request exceeds the configured window.")]);
    let folder = fixture.home().join("models").join("primary");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("manifest.toml"), r#"[model]
id = "primary/model"
name = "Primary model"
backend = "openai_compat"
license_class = "own"
[connection]
config_key = "dead"
[context]
window = 65536
[capabilities]
instruction_tier = "high"
[fallback]
chain = ["backup/model"]
"#).unwrap();
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"backup/model\"\nbase_url = {:?}\ncontext_length = 1024\n[providers.dead]\nbase_url = {:?}\n", backup.base_url(), primary.base_url()));
    let said = fixture.cli(&["run", "--no-setup", "--model", "primary/model", "hello"]).all();
    assert_eq!(primary.requests().len(), 1, "{said}");
    assert!(backup.requests().is_empty(), "the configured fallback ignored context_length: {said}");
    assert!(said.contains("was not sent"), "{said}");
}

#[test]
fn piped_answers_do_not_include_transient_window_status() {
    if let Some(reason) = enforcement::scratch_short_of(8 * 1024 * 1024) {
        enforcement::stood_down("plain window status", Some(&reason), "cargo test --test the_server_window_bounds_the_session_gate piped_answers_do_not_include_transient_window_status -- --nocapture");
        return;
    }
    let fixture = Fixture::new("plain-window-output");
    let server = FakeProvider::start(vec![common::Reply::text("First answer."), common::Reply::text("Second answer.")]);
    metadata(&server, "ollama", 65536);
    let _ = config(&fixture, &server, "ollama", Some(131072));
    let said = fixture.cli_stdin(&["run", "--no-setup"], "hello\nand again\n").all();
    assert!(said.contains("First answer.") && said.contains("Second answer."), "{said}");
    assert!(!said.contains("/65.5K") && !said.contains('\u{1b}'), "{said:?}");
}

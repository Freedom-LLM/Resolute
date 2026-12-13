mod common;

use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Value, json};

struct Page {
    stream: std::os::unix::net::UnixStream,
    lines: std::io::Lines<BufReader<std::os::unix::net::UnixStream>>,
    seen: Vec<Value>,
    mark: usize,
}

impl Page {
    fn open(fixture: &Fixture) -> Page {
        let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
        stream.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let lines = BufReader::new(stream.try_clone().unwrap()).lines();
        Page { stream, lines, seen: Vec::new(), mark: 0 }
    }

    fn send(&mut self, message: Value) {
        self.mark = self.seen.len();
        (&self.stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    }

    fn until(&mut self, what: &str, secs: u64, found: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(secs);
        let from = self.mark;
        loop {
            if let Some(hit) = self.seen[from..].iter().find(|frame| found(frame)) {
                return hit.clone();
            }
            assert!(Instant::now() < deadline, "{what} did not arrive in {secs}s; frames: {:?}", &self.seen[from..]);
            if let Some(Ok(line)) = self.lines.next() {
                self.seen.push(serde_json::from_str(&line).unwrap_or(Value::Null));
            }
        }
    }

    fn ask(&mut self, message: Value) -> Value {
        self.send(message);
        self.until("a reply", 10, |frame| frame["type"] == "reply" || frame["type"] == "error")
    }

    fn event(&mut self, kind: &str, secs: u64) -> Value {
        let kind = kind.to_string();
        self.until(&format!("event {kind}"), secs, move |frame| frame["type"] == "event" && frame["event"]["type"] == kind.as_str())
    }
}

fn install(fixture: &Fixture, id: &str, config_key: &str, chain: &[&str]) {
    let dir = fixture.home().join("models").join(id.replace('/', "-"));
    std::fs::create_dir_all(&dir).unwrap();
    let chain = chain.iter().map(|m| format!("\"{m}\"")).collect::<Vec<_>>().join(", ");
    std::fs::write(
        dir.join("manifest.toml"),
        format!(
            "[model]\nid = \"{id}\"\nname = \"{id}\"\nbackend = \"openai_compat\"\nlicense_class = \"own\"\n\n\
             [connection]\nconfig_key = \"{config_key}\"\n\n[context]\nwindow = 128000\n\n\
             [capabilities]\ninstruction_tier = \"high\"\n\n[fallback]\nchain = [{chain}]\n"
        ),
    )
    .unwrap();
}

fn started(page: &mut Page, fixture: &Fixture) -> String {
    let reply = page.ask(json!({"type": "session.start", "project_path": fixture.project().display().to_string(), "model": "", "detach": true}));
    let id = reply["data"]["session_id"].as_str().unwrap_or_else(|| panic!("no session: {reply}")).to_string();
    page.send(json!({"type": "session.attach", "session_id": id, "view": "events"}));
    page.until("the attach", 10, |frame| frame["type"] == "attached");
    id
}

fn status(page: &mut Page, id: &str) -> Value {
    page.ask(json!({"type": "status", "session_id": id}))["data"].clone()
}

fn idle(page: &mut Page, id: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while status(page, id)["state"] == "running" {
        assert!(Instant::now() < deadline, "the session never left running");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn told_the_model(request: &Value) -> String {
    request["messages"]
        .as_array()
        .and_then(|messages| messages.iter().find(|message| message["role"] == "system"))
        .map(|message| message["content"].to_string())
        .unwrap_or_default()
}

#[test]
fn gate_after_a_model_switch_the_prefix_names_the_model_now_serving() {
    let provider = FakeProvider::start(vec![Reply::text("On the first model."), Reply::text("On the second model.")]);
    let fixture = Fixture::new("prefix-model-switch");
    install(&fixture, "other/model", "otherprov", &[]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n\
         [providers.otherprov]\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let mut page = Page::open(&fixture);
    let id = started(&mut page, &fixture);
    page.send(json!({"type": "input", "session_id": id, "text": "hello"}));
    page.event("model_turn", 20);
    idle(&mut page, &id);
    page.send(json!({"type": "input", "session_id": id, "text": "/model other/model"}));
    page.event("model_change", 20);
    idle(&mut page, &id);
    page.send(json!({"type": "input", "session_id": id, "text": "again"}));
    page.event("model_turn", 20);
    idle(&mut page, &id);

    let asked = provider.requests();
    assert_eq!(asked.len(), 2, "the fixture: two turns were not served: {}", asked.len());
    assert!(told_the_model(&asked[0]).contains("Model: test/model"), "the control: {}", told_the_model(&asked[0]));
    let second = told_the_model(&asked[1]);
    assert!(
        second.contains("Model: other/model") && !second.contains("Model: test/model"),
        "after the switch the model is still told it is the one it replaced: {second}"
    );
}

#[test]
fn gate_a_fallback_model_is_told_it_is_standing_in_and_not_that_it_is_the_primary() {
    let dead = FakeProvider::start(vec![Reply::failure(404, "no such model")]);
    let alive = FakeProvider::start(vec![Reply::text("The fallback model answered.")]);
    let fixture = Fixture::new("prefix-fallback");
    install(&fixture, "primary/model", "dead", &["backup/model"]);
    install(&fixture, "backup/model", "alive", &[]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"primary/model\"\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n\
         [providers.dead]\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n\
         [providers.alive]\nbase_url = \"{1}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        dead.base_url(),
        alive.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let mut page = Page::open(&fixture);
    let id = started(&mut page, &fixture);
    page.send(json!({"type": "input", "session_id": id, "text": "which file does auth read first?"}));
    page.event("model_turn", 20);
    idle(&mut page, &id);

    let served = alive.requests();
    assert!(!served.is_empty(), "the fixture: the fallback never served");
    let told = told_the_model(&served[0]);
    assert!(
        told.contains("Model: backup/model") && told.contains("primary/model") && !told.contains("Model: primary/model"),
        "the fallback model is told it is the primary: {told}"
    );
}

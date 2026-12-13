mod common;

use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Map, Value, json};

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

fn log_of(fixture: &Fixture, id: &str) -> Vec<Value> {
    common::reads::must_read(&fixture.home().join("sessions").join(id).join("events.jsonl"))
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

#[test]
fn a_model_switch_is_in_the_log_and_every_readout_when_it_is_said_not_at_the_next_input() {
    let provider = FakeProvider::start(vec![Reply::text("On the first model.")]);
    let fixture = Fixture::new("readout-model-at-once");
    install(&fixture, "other/model", "otherprov", &[]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n\
         [providers.otherprov]\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let daemon = fixture.start_daemon();
    let mut page = Page::open(&fixture);
    let id = started(&mut page, &fixture);
    page.send(json!({"type": "input", "session_id": id, "text": "hello"}));
    page.event("model_turn", 20);
    idle(&mut page, &id);

    page.send(json!({"type": "input", "session_id": id, "text": "/model other/model"}));
    page.until("the switch said", 10, |frame| frame["type"] == "said" && frame["text"] == "Model: other/model");
    page.event("model_change", 10);
    let now = status(&mut page, &id);
    assert_eq!(now["model"], "other/model", "the session said it switched and status still names the model it left: {now}");
    let logged = log_of(&fixture, &id);
    let changed: Vec<&Value> = logged.iter().filter(|e| e["type"] == "model_change").collect();
    assert_eq!(changed.len(), 1, "the switch the session said is not in its log until the operator types again: {logged:?}");
    assert_eq!(changed[0]["payload"]["to_model"], "other/model");

    let _ = fixture.cli(&["daemon", "stop"]);
    drop(daemon);
    let listed = fixture.cli(&["sessions", "--all"]).all();
    let line = listed.lines().find(|line| line.starts_with(&id)).unwrap_or_default().to_string();
    assert!(line.contains("other/model"), "a switch said before the daemon stopped is not what `resolute sessions` reads:\n{listed}");
}

#[test]
fn a_model_switched_in_a_live_session_is_what_every_readout_says_served_it() {
    let provider = FakeProvider::start(vec![Reply::text("On the first model."), Reply::text("On the second model.")]);
    let fixture = Fixture::new("readout-model");
    install(&fixture, "other/model", "otherprov", &[]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n\
         [providers.otherprov]\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let daemon = fixture.start_daemon();
    let mut page = Page::open(&fixture);
    let id = started(&mut page, &fixture);
    page.send(json!({"type": "input", "session_id": id, "text": "hello"}));
    page.event("model_turn", 20);
    idle(&mut page, &id);
    assert_eq!(status(&mut page, &id)["model"], "test/model", "the control failed: the session did not start on the configured model");

    page.send(json!({"type": "input", "session_id": id, "text": "/model other/model"}));
    page.until("the switch said", 10, |frame| frame["type"] == "said" && frame["text"] == "Model: other/model");
    page.event("model_change", 20);
    idle(&mut page, &id);
    page.send(json!({"type": "input", "session_id": id, "text": "again"}));
    page.event("model_turn", 20);
    idle(&mut page, &id);
    let now = status(&mut page, &id);
    assert_eq!(now["model"], "other/model", "status still names the model the log records the session switched away from: {now}");
    let listed = page.ask(json!({"type": "list", "all": true}));
    let row = listed["data"]["sessions"].as_array().and_then(|rows| rows.iter().find(|row| row["session_id"] == id.as_str()).cloned()).unwrap_or_default();
    assert_eq!(row["model"], "other/model", "the session list still names the model the log records the session switched away from: {row}");

    page.send(json!({"type": "input", "session_id": id, "text": "/end"}));
    page.until("the close on /end", 20, |frame| frame["type"] == "closed");
    drop(page);
    let _ = fixture.cli(&["daemon", "stop"]);
    drop(daemon);

    let sessions = fixture.cli(&["sessions", "--all"]).all();
    let line = sessions.lines().find(|line| line.starts_with(&id)).unwrap_or_default();
    assert!(line.contains("other/model"), "`resolute sessions` names the start model of a session its log records as switched:\n{sessions}");

    let by_model = fixture.cli(&["usage", "--by-model", "--json"]).stdout;
    let rows: Value = serde_json::from_str(by_model.trim()).unwrap_or_else(|_| panic!("usage --by-model --json: {by_model}"));
    let models: Vec<&str> = rows["by_model"].as_array().map(|rows| rows.iter().filter_map(|row| row["model"].as_str()).collect()).unwrap_or_default();
    assert!(models.contains(&"other/model"), "`usage --by-model` files the turn the second model served under the first: {rows}");
    assert!(models.contains(&"test/model"), "the control failed: the turn the first model served is not counted: {rows}");

    let receipt = fixture.cli(&["log", &id, "--context"]).all();
    assert!(receipt.contains("Model: other/model"), "the context receipt names the start model of a session its log records as switched:\n{receipt}");

    let one = fixture.cli(&["usage", &id, "--json"]).stdout;
    let said: Value = serde_json::from_str(one.trim()).unwrap_or_else(|_| panic!("usage <id> --json: {one}"));
    assert_eq!(said["model"], "other/model", "`resolute usage` names the start model of a session its log records as switched: {said}");
    let table = fixture.cli(&["usage", "--all"]).all();
    let row = table.lines().find(|line| line.starts_with(&id)).unwrap_or_default().to_string();
    assert!(row.trim_end().ends_with("other/model"), "`resolute usage --all` names the start model of a session its log records as switched:\n{table}");
}

#[test]
fn every_reader_names_the_chosen_model_and_the_fallback_only_for_the_turn_it_served() {
    let dead = FakeProvider::start(vec![Reply::failure(404, "no such model"), Reply::text("The primary model answered.")]);
    let alive = FakeProvider::start_holding(vec![Reply::text("The fallback model answered.")], 0, Duration::from_secs(4));
    let fixture = Fixture::new("readout-fallback");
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
    let before = status(&mut page, &id);
    assert_eq!(before["model"], "primary/model", "the control failed: the session did not start on the configured model");
    assert_eq!(before["fell_back_to"], Value::Null, "a session that never fell back names a fallback: {before}");

    page.send(json!({"type": "input", "session_id": id, "text": "which file does auth read first?"}));
    page.event("model_fallback", 20);
    let during = status(&mut page, &id);
    assert_eq!(during["state"], "running", "the control failed: the fallback turn was over before status was read: {during}");
    assert_eq!(during["model"], "primary/model", "a fallback took the place of the operator's choice as the session's model: {during}");
    assert_eq!(during["fell_back_to"], "backup/model", "while the fallback serves the turn, status does not say so: {during}");
    let said = during["model_said"].as_str().unwrap_or_default().to_string();
    assert!(said.contains("primary/model") && said.contains("backup/model"), "the page's sentence leaves out one of the two models: {during}");
    let live = fixture.cli(&["sessions"]).all();
    let line = live.lines().find(|line| line.starts_with(&id)).unwrap_or_default().to_string();
    assert!(line.contains(&said), "`resolute sessions` and the page say different things about a live fallback:\n{live}\npage: {said}");
    page.event("model_turn", 20);
    idle(&mut page, &id);

    page.send(json!({"type": "input", "session_id": id, "text": "and then?"}));
    page.event("model_turn", 20);
    idle(&mut page, &id);
    let after = status(&mut page, &id);
    assert_eq!(after["model"], "primary/model", "{after}");
    assert_eq!(after["fell_back_to"], Value::Null, "the turn after the fallback ran on the chosen model and status still names the fallback: {after}");

    let log = log_of(&fixture, &id);
    let stamped: Vec<&str> = log.iter().filter(|e| e["type"] == "model_turn").map(|e| e["model_id"].as_str().unwrap_or("none")).collect();
    assert_eq!(stamped, vec!["backup/model", "primary/model"], "a model_turn is stamped with a model that did not serve it: {stamped:?}");

    let by_model = fixture.cli(&["usage", "--by-model", "--json"]).stdout;
    assert!(by_model.contains("backup/model") && by_model.contains("primary/model"), "`resolute usage` does not file each turn under the model that served it: {by_model}");
    let receipt = fixture.cli(&["log", &id, "--context"]).all();
    let receipt_model = receipt.lines().find(|l| l.starts_with("Model: ")).unwrap_or_default().to_string();
    assert!(receipt_model.starts_with("Model: primary/model") && !receipt_model.contains("fell back"), "the receipt's model is not the chosen one once the fallback's turn is over:\n{receipt}");

    let listed = fixture.cli(&["sessions", "--all", "--json"]).stdout;
    let rows: Value = serde_json::from_str(listed.trim()).unwrap_or_else(|_| panic!("sessions --json: {listed}"));
    let row = rows["sessions"].as_array().and_then(|rows| rows.iter().find(|r| r["id"] == id.as_str())).cloned().unwrap_or(Value::Null);
    assert_eq!(row["model"], "primary/model", "{row}");
    assert_eq!(row["fell_back_to"], Value::Null, "`resolute sessions` names a fallback whose turn is over: {row}");
}

#[test]
fn a_log_folds_a_fallback_the_same_way_the_daemon_does() {
    let fixture = Fixture::new("readout-fallback-log");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"primary/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"test-key\"\n");
    let id = a_logged_session(&fixture, "primary/model", |session| {
        session.user_msg("first").unwrap();
        session.record("model_fallback", payload(json!({"from_model": "primary/model", "to_model": "backup/model", "reason": "not_found", "http_status": 404}))).unwrap();
        session.serve_a_fallback("backup/model", None);
        session.transition(resolute::session::state::State::WaitingPermission, resolute::session::state::Reason::WaitingForPermission).unwrap();
        session.transition(resolute::session::state::State::Running, resolute::session::state::Reason::PermissionGranted).unwrap();
        session.model_turn(Some("served by the fallback after a permission prompt"), &[], "stop", None, None, false, 0).unwrap();
    });
    let receipt = fixture.cli(&["log", &id, "--context"]).all();
    assert!(receipt.contains("Model: primary/model (its latest turn fell back to backup/model)"), "a permission prompt in the middle of a turn ended its fallback in the receipt:\n{receipt}");
    let listed = fixture.cli(&["sessions", "--all"]).all();
    let line = listed.lines().find(|line| line.starts_with(&id)).unwrap_or_default().to_string();
    assert!(line.contains("backup/model"), "`resolute sessions` drops the fallback its log records for the latest turn:\n{listed}");
    let usage = fixture.cli(&["usage", "--by-model", "--json"]).stdout;
    assert!(usage.contains("backup/model"), "`resolute usage` files the fallback's turn under the chosen model after a permission prompt: {usage}");
}

#[test]
fn a_resumed_session_counts_the_turns_its_log_records() {
    let provider = FakeProvider::start(vec![Reply::text("One."), Reply::text("Two."), Reply::text("Three.")]);
    let fixture = Fixture::new("readout-turns");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let mut page = Page::open(&fixture);
    let id = started(&mut page, &fixture);
    for text in ["one", "two"] {
        page.send(json!({"type": "input", "session_id": id, "text": text}));
        page.event("model_turn", 20);
        idle(&mut page, &id);
    }
    assert_eq!(status(&mut page, &id)["turns"], 2, "the control failed: two turns were not counted before the resume");
    drop(page);
    fixture.stop_daemon();
    let _restarted = fixture.start_daemon();

    let mut again = Page::open(&fixture);
    again.send(json!({"type": "session.attach", "session_id": id, "view": "events"}));
    again.until("the attach that resumes it", 20, |frame| frame["type"] == "attached");
    let resumed = status(&mut again, &id);
    assert_eq!(resumed["turns"], 2, "a resumed session counts 0 turns though its log records 2: {resumed}");
    let listed = fixture.cli(&["sessions"]).all();
    let line = listed.lines().find(|line| line.starts_with(&id)).unwrap_or_default().to_string();
    assert!(line.split_whitespace().any(|word| word == "2"), "`resolute sessions` shows the resumed session without its 2 turns:\n{listed}");
}

fn a_logged_session(fixture: &Fixture, model: &str, record: impl FnOnce(&mut resolute::session::live::LiveSession)) -> String {
    let layout = resolute::storage::Layout::at(fixture.home());
    let mut session = resolute::session::live::LiveSession::start(
        &layout,
        resolute::storage::perms::Policy::default(),
        4096,
        &fixture.project().display().to_string(),
        model,
        Map::new(),
        None,
        None,
        None,
        None,
    )
    .expect("a session log");
    session
        .transition(resolute::session::state::State::Running, resolute::session::state::Reason::OperatorInitiated)
        .unwrap();
    record(&mut session);
    session.detach(resolute::session::state::Reason::OperatorInitiated).unwrap();
    session.id().to_string()
}

fn payload(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => panic!("a payload is an object"),
    }
}

#[test]
fn a_lock_the_resume_does_not_carry_is_recorded_released_and_status_leaves_it_out() {
    let fixture = Fixture::new("readout-lock");
    let modes = fixture.home().join("modes").join("checked");
    std::fs::create_dir_all(&modes).unwrap();
    std::fs::write(modes.join("resolute.toml"), "[mode]\nname = \"checked\"\nversion = \"1.0.0\"\nsummary = \"Enforces VERIFY.\"\nlicense = \"AGPL-3.0\"\n\n[layers]\nfull = \"checked-full.md\"\n\n[policy]\nenforce_gates = [\"VERIFY\"]\n").unwrap();
    std::fs::write(modes.join("checked-full.md"), "CHECKED MODE\n\nYou are always at exactly one gate: SCOPE → VERIFY → REPORT.\n").unwrap();
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n");
    let id = a_logged_session(&fixture, "test/model", |session| {
        session.record("mode_change", payload(json!({"action": "activate", "mode": "checked", "stack": ["checked"]}))).unwrap();
        session.record("gate_change", payload(json!({"from_gate": "SCOPE", "to_gate": "VERIFY", "mode": "checked", "trigger": "mode_rule"}))).unwrap();
        session.record("lock_engaged", payload(json!({"gate": "VERIFY", "held_by": "system", "reason": "verification_required"}))).unwrap();
    });
    let _daemon = fixture.start_daemon();
    let mut page = Page::open(&fixture);
    page.send(json!({"type": "session.attach", "session_id": id, "view": "events"}));
    page.until("the attach that resumes it", 20, |frame| frame["type"] == "attached");
    let gates = status(&mut page, &id)["gates"].clone();
    assert_eq!(gates["current"]["gate"], "SCOPE", "the control failed: the resumed session's gate cycle did not restart at its first gate: {gates}");
    assert_eq!(gates["locked"], json!([]), "status says a gate is locked that the resumed session does not hold: {gates}");
    let log = log_of(&fixture, &id);
    let released: Vec<&Value> = log.iter().filter(|event| event["type"] == "lock_released").collect();
    assert_eq!(released.len(), 1, "the resume did not record the end of the lock it does not carry: {log:?}");
    assert_eq!(released[0]["payload"]["gate"], "VERIFY");
    assert_eq!(released[0]["payload"]["reason"], "not_carried_over_a_resume");
}

#[test]
fn the_context_receipt_follows_the_model_the_toggle_and_who_released_a_prune() {
    let fixture = Fixture::new("readout-receipt");
    install(&fixture, "other/model", "otherprov", &[]);
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"test-key\"\n");
    let id = a_logged_session(&fixture, "test/model", |session| {
        session.record("model_change", payload(json!({"from_model": "test/model", "to_model": "other/model", "from_license_class": "own", "to_license_class": "own", "operator_initiated": true}))).unwrap();
        session.record(resolute::context::prune::PRUNED_EVENT, payload(json!({"pruned_spans": [], "tokens_freed": 300, "released": true}))).unwrap();
        session.record(resolute::context::prune::PRUNED_EVENT, payload(json!({"pruned_spans": [], "tokens_freed": 200, "forced": true}))).unwrap();
        session.record(resolute::context::prune::PRUNED_EVENT, payload(json!({"pruned_spans": [], "tokens_freed": 100}))).unwrap();
        session.record(resolute::context::settings::TOGGLE_EVENT, payload(json!({"enabled": false}))).unwrap();
    });
    let receipt = fixture.cli(&["log", &id, "--context"]).all();
    assert!(receipt.contains("Model: other/model"), "the receipt names the model the log records the session switched away from:\n{receipt}");
    assert!(receipt.contains("Context management: off"), "the receipt prints thresholds for a session whose log records context management off:\n{receipt}");
    assert!(receipt.contains("Pruning events: 3 (1 boundary, 1 forced, 1 released by the agent)"), "the receipt counts a prune the agent released as one the window forced or reached:\n{receipt}");

    let on = a_logged_session(&fixture, "test/model", |session| {
        session.record(resolute::context::settings::TOGGLE_EVENT, payload(json!({"enabled": false}))).unwrap();
        session.record(resolute::context::settings::TOGGLE_EVENT, payload(json!({"enabled": true}))).unwrap();
    });
    let back_on = fixture.cli(&["log", &on, "--context"]).all();
    assert!(!back_on.contains("Context management: off"), "the control failed: a toggle turned back on reads as off:\n{back_on}");
}

fn reported(tokens_in: u64) -> resolute::gateway::Usage {
    resolute::gateway::Usage { tokens_in_scope: None, tokens_in: Some(tokens_in), tokens_out: Some(10), total_tokens: None, cost: None, cached_tokens: None, cache_write_tokens: None, reasoning_tokens: None }
}

#[test]
fn the_counterfactual_adds_only_what_was_pruned_before_the_peak() {
    let fixture = Fixture::new("readout-counterfactual");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"test-key\"\n");
    let id = a_logged_session(&fixture, "test/model", |session| {
        session.user_msg("first").unwrap();
        session.record(resolute::context::prune::PRUNED_EVENT, payload(json!({"pruned_spans": [], "tokens_freed": 100}))).unwrap();
        session.model_turn(Some("one"), &[], "stop", Some(reported(1000)), None, false, 0).unwrap();
        session.record(resolute::context::prune::PRUNED_EVENT, payload(json!({"pruned_spans": [], "tokens_freed": 400}))).unwrap();
        session.user_msg("second").unwrap();
        session.model_turn(Some("two"), &[], "stop", Some(reported(600)), None, false, 0).unwrap();
    });
    let receipt = fixture.cli(&["log", &id, "--context"]).all();
    assert!(receipt.contains("Peak context: 1000 tokens"), "the control failed: the peak is not the largest reported prompt:\n{receipt}");
    assert!(receipt.contains("Pruning events: 2"), "the control failed: both prunes are not in the log:\n{receipt}");
    assert!(
        receipt.contains("Counterfactual (without pruning): 1100 tokens"),
        "the counterfactual adds a prune recorded after the peak turn, which could not have been in the tail at peak:\n{receipt}"
    );
    assert!(receipt.contains("Tokens saved: 100 (9.1% reduction)"), "the saving is not the counterfactual less the peak:\n{receipt}");
}

fn fell_back_then(fixture: &Fixture, after: impl FnOnce(&mut resolute::session::live::LiveSession)) -> String {
    a_logged_session(fixture, "primary/model", |session| {
        session.user_msg("first").unwrap();
        session.record("model_fallback", payload(json!({"from_model": "primary/model", "to_model": "backup/model", "reason": "not_found", "http_status": 404}))).unwrap();
        session.serve_a_fallback("backup/model", None);
        after(session);
    })
}

fn sessions_line(fixture: &Fixture, id: &str) -> String {
    let listed = fixture.cli(&["sessions", "--all"]).all();
    listed.lines().find(|line| line.starts_with(id)).unwrap_or_default().to_string()
}

#[test]
fn a_fallback_is_named_only_while_the_log_shows_it_serving() {
    let fixture = Fixture::new("readout-fallback-ends");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"primary/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"test-key\"\n");

    let failed = fell_back_then(&fixture, |session| {
        session.record("error", payload(json!({"source": "model", "message": "the fallback refused too", "recoverable": false}))).unwrap();
    });
    assert!(
        !sessions_line(&fixture, &failed).contains("fell back"),
        "a turn whose fallback failed, so nothing served it, still reads as served by the fallback: {}",
        sessions_line(&fixture, &failed)
    );

    let exhausted = fell_back_then(&fixture, |session| {
        session.record("model_chain_exhausted", payload(json!({"primary_model": "primary/model", "attempted": [{"model": "backup/model", "reason": "not_found"}], "last_error": "not found"}))).unwrap();
    });
    assert!(!sessions_line(&fixture, &exhausted).contains("fell back"), "an exhausted chain still reads as a fallback serving: {}", sessions_line(&fixture, &exhausted));

    let retried = fell_back_then(&fixture, |session| {
        session.record("error", payload(json!({"source": "model", "message": "timed out", "recoverable": true, "context": {"timeout": true, "model_id": "backup/model", "attempt": 1}}))).unwrap();
        session.model_turn(Some("answered on the retry"), &[], "stop", None, None, false, 0).unwrap();
    });
    assert!(
        sessions_line(&fixture, &retried).contains("fell back to backup/model"),
        "a timed-out attempt the fallback then answered on retry ended the fallback's label: {}",
        sessions_line(&fixture, &retried)
    );

    let unstamped = fell_back_then(&fixture, |session| {
        session.set_serving_model(None, None);
        session.model_turn(Some("nobody said who answered"), &[], "stop", None, None, false, 0).unwrap();
    });
    assert!(
        sessions_line(&fixture, &unstamped).contains("fell back to backup/model"),
        "a model_turn that names no model was read as the chosen model answering: {}",
        sessions_line(&fixture, &unstamped)
    );
}

#[test]
fn context_status_after_a_resume_counts_what_the_log_records() {
    let fixture = Fixture::new("readout-context-resume");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"test-key\"\n");
    let id = a_logged_session(&fixture, "test/model", |session| {
        session.record(resolute::context::prune::PRUNED_EVENT, payload(json!({"pruned_spans": [], "tokens_freed": 700}))).unwrap();
        session.record(resolute::context::prune::COMPACTED_EVENT, payload(json!({"from_seq": 3, "to_seq": 4, "tokens_before": 900, "tokens_after": 90, "summary_model": "test/model"}))).unwrap();
    });
    let resumed = fixture.cli_stdin(&["resume", &id, "--no-setup"], "/context expand\n");
    let said = resumed.all();
    assert!(said.contains("Context Management: ON"), "the control failed: the resumed session did not answer /context expand:\n{said}");
    assert!(said.contains("Tokens saved (pruning): 700 tokens"), "after a resume /context forgets what pruning saved before it:\n{said}");
    assert!(said.contains("Compaction events: 1"), "after a resume /context forgets the compaction its log records:\n{said}");
}

#[test]
fn an_undo_does_not_restore_again_what_was_already_undone() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"notes.txt\",\"content\":\"written by the session\"}"),
        Reply::text("Written."),
    ]);
    let fixture = Fixture::new("readout-undo");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        provider.base_url()
    ));
    let run = fixture.cli_stdin(&["run", "--no-setup", "write the notes"], "");
    let target = fixture.project().join("notes.txt");
    assert!(target.exists(), "the control failed: the session did not write:\n{}", run.all());
    let events = fixture.events();
    let session = events[0]["session"].as_str().unwrap().to_string();
    let call = events.iter().find(|event| event["type"] == "tool_call").expect("a tool call")["seq"].to_string();

    let first = fixture.cli(&["undo", &call, "--cascade", "--session", &session]);
    assert!(first.all().contains("Undid 1 write events"), "the control failed: the first cascade did not undo the write:\n{}", first.all());
    assert!(!target.exists(), "the control failed: the undone write is still on disk");
    std::fs::write(&target, "written by hand after the undo").unwrap();

    let second = fixture.cli(&["undo", &call, "--cascade", "--session", &session]);
    assert!(!second.all().contains("Undid"), "a second cascade restored again a write the log records as undone:\n{}", second.all());
    assert!(second.all().contains("already undone"), "a second cascade did not say the write was already undone:\n{}", second.all());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "written by hand after the undo", "a second cascade clobbered a file the operator wrote after the first");
    let restores = fixture.events().iter().filter(|event| event["type"] == "file_restored").count();
    assert_eq!(restores, 1, "the log records the same write restored twice");

    let single = fixture.cli(&["undo", &call, "--session", &session]);
    assert!(single.all().contains("already undone"), "an undo of one write the log records as undone did not say so:\n{}", single.all());
}

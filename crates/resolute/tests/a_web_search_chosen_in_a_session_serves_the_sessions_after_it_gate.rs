mod common;

use common::{FakeProvider, Fixture, Reply};
use std::io::{BufRead, BufReader, Write};

struct Engine {
    port: u16,
    asked: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl Engine {
    fn serve() -> Engine {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = asked.clone();
        std::thread::spawn(move || {
            let body = serde_json::json!({"results": [{"title": "Found", "url": "https://example.org/", "content": "the chosen engine answered"}]}).to_string();
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut reader = BufReader::new(&stream);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                let mut stream: &std::net::TcpStream = &stream;
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        Engine { port, asked }
    }

    fn address(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }
}

fn search_results(fixture: &Fixture, session: &str) -> Vec<serde_json::Value> {
    let log = common::reads::must_read(&fixture.home().join("sessions").join(session).join("events.jsonl"));
    log.lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| event["type"] == "tool_result" && event["payload"]["tool"] == "WebSearch")
        .map(|event| event["payload"].clone())
        .collect()
}

fn engine_named(payload: &serde_json::Value) -> String {
    format!("{} {}", payload["result"]["search"].as_str().unwrap_or_default(), payload["error"].as_str().unwrap_or_default())
}

struct Watching {
    stream: std::os::unix::net::UnixStream,
    lines: std::io::Lines<BufReader<std::os::unix::net::UnixStream>>,
    session: String,
}

impl Watching {
    fn open(fixture: &Fixture) -> Watching {
        let run = fixture.cli(&["run", "--detach", "--no-setup"]);
        let session = run
            .stdout
            .split_whitespace()
            .find(|word| word.starts_with("s_"))
            .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
            .to_string();
        let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
        stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
        let lines = BufReader::new(stream.try_clone().expect("a second handle")).lines();
        let mut watching = Watching { stream, lines, session };
        watching.send(serde_json::json!({"type": "session.attach", "view": "events"}));
        watching
    }

    fn send(&mut self, mut message: serde_json::Value) {
        message["session_id"] = serde_json::Value::from(self.session.clone());
        self.stream.write_all(format!("{message}\n").as_bytes()).unwrap();
    }

    fn type_in(&mut self, text: &str) {
        self.send(serde_json::json!({"type": "input", "text": text}));
    }

    fn until(&mut self, wanted: &dyn Fn(&serde_json::Value) -> bool) -> serde_json::Value {
        for line in self.lines.by_ref() {
            let Ok(line) = line else { break };
            let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
            if wanted(&frame) {
                return frame;
            }
        }
        serde_json::Value::Null
    }
}

fn said(wanted: &'static str) -> impl Fn(&serde_json::Value) -> bool {
    move |frame| frame["type"] == "said" && frame["text"].as_str().is_some_and(|text| text.contains(wanted))
}

fn answered(wanted: &'static str) -> impl Fn(&serde_json::Value) -> bool {
    move |frame| frame["type"] == "event" && frame.to_string().contains(wanted)
}

#[test]
fn web_search_chosen_in_a_running_session_is_used_by_the_next_session_and_not_this_one() {
    let engine = Engine::serve();
    let search = |query: &str| Reply::tool("WebSearch", &format!("{{\"query\":\"{query}\",\"limit\":3}}"));
    let provider = FakeProvider::start(vec![
        search("before"),
        Reply::text("Before."),
        search("after"),
        Reply::text("After."),
        search("next"),
        Reply::text("Next."),
    ]);
    let fixture = Fixture::new("web-next-session");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n\n[network]\negress_allowlist = [\"{}\"]\n",
        provider.base_url(),
        engine.address()
    ));
    let _daemon = fixture.start_daemon();

    let mut first = Watching::open(&fixture);
    first.type_in("First.");
    let before = first.until(&answered("Before."));
    first.type_in("/web-config");
    let menu = first.until(&said("SearXNG"));
    let searxng = menu["text"]
        .as_str()
        .unwrap_or_default()
        .lines()
        .find(|line| line.contains("SearXNG"))
        .and_then(|line| line.trim().split('.').next())
        .unwrap_or_default()
        .to_string();
    first.type_in(&searxng);
    let _ = first.until(&said("Instance URL"));
    first.type_in(&format!("http://{}", engine.address()));
    let saved = first.until(&said("Web search:"));
    first.type_in("Second.");
    let after = first.until(&answered("After."));

    let mut next = Watching::open(&fixture);
    next.type_in("Third.");
    let later = next.until(&answered("Next."));
    let _ = fixture.cli(&["daemon", "stop"]);

    assert!(
        [&before, &menu, &saved, &after, &later].iter().all(|frame| !frame.is_null()),
        "a session never reached the turn it was driven to, so nothing is measured: {before} {menu} {saved} {after} {later}"
    );
    let first_searches = search_results(&fixture, &first.session);
    let next_searches = search_results(&fixture, &next.session);
    assert_eq!(first_searches.len(), 2, "the first session did not search twice: {first_searches:?}");
    assert_eq!(next_searches.len(), 1, "the next session did not search: {next_searches:?}");
    assert!(
        !engine_named(&first_searches[0]).contains("SearXNG") && !engine_named(&first_searches[0]).contains("searxng"),
        "the control failed: the first search used the engine before it was chosen: {}",
        first_searches[0]
    );
    assert!(
        next_searches[0]["success"] == true && engine_named(&next_searches[0]).contains("Configured search provider: searxng"),
        "web search was chosen and saved, yet a session started afterwards did not use it: {}",
        next_searches[0]
    );
    assert!(
        !engine_named(&first_searches[1]).contains("Configured search provider: searxng"),
        "a running session took up a configuration change it should keep for the next session: {}",
        first_searches[1]
    );
    assert_eq!(engine.asked.load(std::sync::atomic::Ordering::SeqCst), 1, "the chosen engine was asked by a session other than the next one");
    let told = saved["text"].as_str().unwrap_or_default();
    assert!(!told.contains("model"), "a web search change was answered with a line about a model: {told}");
    assert!(
        told.contains("sessions you start from now on")
            && told.contains("Restrictions on network destinations")
            && told.contains("before this session's next action"),
        "the operator was not told which sessions use the web search they chose: {told}"
    );
}

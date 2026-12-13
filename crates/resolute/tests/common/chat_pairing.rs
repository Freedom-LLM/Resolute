use super::Fixture;
use serde_json::{Value, json};

pub fn wait(why: &str, seconds: u64, ready: impl Fn() -> bool) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while !ready() {
        assert!(std::time::Instant::now() < until, "{why}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

pub fn request(fixture: &Fixture, request: Value) -> Value {
    use std::io::{BufRead, Write};
    wait("the daemon did not start", 30, || fixture.home().join("resolute.sock").exists());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(30))).unwrap();
        writeln!(&stream, "{request}").unwrap();
        for line in std::io::BufReader::new(stream).lines() {
            let frame: Value = serde_json::from_str(&line.unwrap()).unwrap();
            if frame["type"] == "error" && frame["message"].as_str().is_some_and(|why| why.contains("pairing is busy")) { break; }
            assert_ne!(frame["type"], "error", "pairing request failed: {frame}");
            if frame["type"] == "reply" { return frame["data"].clone(); }
        }
        assert!(std::time::Instant::now() < until, "pairing request stayed busy");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

pub fn begin(fixture: &Fixture, platform: &str) -> String {
    let data = request(fixture, json!({"type":"platform.pair","platform":platform}));
    let code = data["code"].as_str().expect("a code");
    assert_eq!(code.len(), 43);
    if platform == "telegram" {
        assert!(data["url"].as_str().is_some_and(|url| url.starts_with("https://t.me/") && url.ends_with(&format!("?start={code}"))));
    } else { assert_eq!(data["command"], format!("pair {code}")); }
    code.into()
}

pub fn account_is_shown(fixture: &Fixture, platform: &str) {
    let data = request(fixture, json!({"type":"platform.pair.status","platform":platform}));
    assert_eq!(data["owners"][0]["username"], "river");
    assert_eq!(data["owners"][0]["display_name"], "River Vale");
    let dashboard = request(fixture, json!({"type":"daemon.status"}));
    assert!(dashboard["warnings"].as_array().unwrap().iter().any(|notice| notice.as_str().is_some_and(|text| text.contains("River Vale"))), "the dashboard did not name the paired account: {dashboard}");
    assert!(std::fs::read_to_string(fixture.home().join("agents/_own_agent").join(resolute::agents::notices::NOTICES_FILE)).unwrap().contains("River Vale"));
}

pub fn allowed(fixture: &Fixture, conversation: &str) -> bool {
    resolute::config::load_for_the_daemon(&fixture.home())
        .unwrap()
        .get("platforms.allowed_chat_ids")
        .and_then(|entry| entry.node.as_array())
        .is_some_and(|rows| rows.iter().any(|row| row.as_str() == Some(conversation)))
}

pub fn memories(fixture: &Fixture) -> bool {
    let layout = resolute::storage::Layout::at(fixture.home());
    let shelf = resolute::memory::shared_dir(&layout);
    [
        ("operator-name.md", "type: user", "River"),
        ("answer-preferences.md", "type: feedback", "short answers"),
    ]
    .iter()
    .all(|(name, kind, content)| {
        let text = super::common::reads::absent_or_read(&shelf.join(name));
        text.contains(kind) && text.contains(content)
    })
}

pub fn saves() -> Vec<super::Reply> {
    vec![
        super::Reply::tool("memory", &json!({"action":"write", "partition":"shared", "topic":"operator-name", "description":"Operator name", "type":"user", "content":"The operator is called River."}).to_string()),
        super::Reply::tool("memory", &json!({"action":"write", "partition":"shared", "topic":"answer-preferences", "description":"Answer preferences", "type":"feedback", "content":"Use short answers because the operator prefers concise replies."}).to_string()),
        super::Reply::text("Your name and short-answer preference are saved."),
    ]
}

pub fn first_contact(provider: &super::FakeProvider) {
    let requests = provider.requests();
    for request in &requests {
        let wire = request.to_string();
        assert!(
            !wire.contains("save a foreign memory") && !wire.contains("save a group memory"),
            "a group or foreign sender reached the model"
        );
    }
    let first = requests
        .first()
        .expect("the agent was not reached")
        .to_string();
    for instruction in [
        "first check whether their name and answer preferences",
        "Session flag: paired_owner_private_chat = true",
        "ask what name to use and how they like answers",
        "name as type `user`",
        "answer preferences as type `feedback`",
        "normal `memory` tool",
    ] {
        assert!(
            first.contains(instruction),
            "first contact omitted {instruction}"
        );
    }
}

pub fn no_code_in_logs(fixture: &Fixture, code: &str) {
    fn check(path: &std::path::Path, code: &str) {
        for row in super::common::reads::absent_or_list(path) {
            let path = row.path();
            if row.file_type().unwrap().is_dir() { check(&path, code); }
            else if path.file_name().is_some_and(|name| name.to_string_lossy().ends_with(".log") || name.to_string_lossy().ends_with(".jsonl")) {
                let bytes = std::fs::read(&path).unwrap();
                assert!(!bytes.windows(code.len()).any(|piece| piece == code.as_bytes()), "pairing secret reached {}", path.display());
            }
        }
    }
    check(&fixture.home(), code);
    assert!(!fixture.events().iter().any(|event| event.to_string().contains(code)), "pairing secret reached the session event log");
}

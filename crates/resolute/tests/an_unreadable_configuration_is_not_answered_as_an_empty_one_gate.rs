mod common;

use std::io::{BufRead, BufReader, Write};

use common::Fixture;

fn ask(socket: &std::path::Path, message: serde_json::Value) -> serde_json::Value {
    let stream = std::os::unix::net::UnixStream::connect(socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    for line in BufReader::new(&stream).lines() {
        let frame: serde_json::Value = serde_json::from_str(&line.expect("a frame")).expect("json");
        if frame["type"] == "reply" || frame["type"] == "error" {
            return frame;
        }
    }
    panic!("the daemon closed without answering {message}");
}

#[test]
fn a_configuration_that_stops_parsing_is_named_rather_than_read_as_nothing_set() {
    let fixture = Fixture::new("unreadable-configuration");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\n\
         api_key = \"sk-held-key-0001\"\n\n[platforms.telegram]\ntoken = \"123:abc-token-held\"\n",
    );
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");

    let control = ask(&socket, serde_json::json!({"type": "settings", "keys": ["model.backend"]}));
    assert_eq!(control["data"]["settings"][0]["value"], "custom", "the control failed: {control}");

    let config = fixture.home().join("config.toml");
    let body = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, body + "\nthis is = = not toml\n").unwrap();

    for message in [
        serde_json::json!({"type": "settings", "keys": ["model.backend", "model.api_key"]}),
        serde_json::json!({"type": "deploy.targets"}),
        serde_json::json!({"type": "deploy", "session_id": "s_none", "platform": "telegram", "destination": "123"}),
        serde_json::json!({"type": "models"}),
        serde_json::json!({"type": "providers"}),
    ] {
        let answer = ask(&socket, message.clone());
        assert_eq!(answer["type"], "error", "{message} was answered from an empty configuration: {answer}");
        let said = answer["message"].as_str().unwrap_or_default();
        assert!(
            said.contains("could not be read") && said.contains("config.toml"),
            "{message} does not name the configuration that could not be read: {said}"
        );
        assert!(!said.contains("No Telegram token is configured"), "{said}");
    }
}

#[test]
fn the_scheduler_says_its_deliveries_wait_while_the_configuration_cannot_be_read() {
    let fixture = Fixture::new("unreadable-configuration-cron");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\n\
         api_key = \"sk-held-key-0001\"\n\n[schedule]\nreminder_delivery = \"telegram\"\nreminder_destination = \"123\"\n\n\
         [platforms.telegram]\ntoken = \"123:abc-token-held\"\n",
    );
    let _daemon = fixture.start_daemon();
    let log = fixture.home().join("daemon.log");
    let config = fixture.home().join("config.toml");
    let body = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, body.clone() + "\nthis is = = not toml\n").unwrap();

    let waits = "The configuration could not be read, so reminders, automation deliveries and scheduled backups wait until it can be";
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(40);
    while std::time::Instant::now() < deadline && !common::reads::absent_or_read(&log).contains(waits) {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let said = common::reads::read_for_a_message(&log);
    let line = said.lines().find(|line| line.contains(waits)).unwrap_or_else(|| {
        panic!("the scheduler went on with a configuration it could not read and said nothing:\n{said}")
    });
    assert!(line.contains("config.toml"), "the line does not name the file: {line}");
    assert_eq!(said.matches(waits).count(), 1, "the same failure was logged on every tick:\n{said}");

    std::fs::write(&config, body).unwrap();
    let resumed = "The configuration reads again, so reminders, automation deliveries and scheduled backups resume";
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(40);
    while std::time::Instant::now() < deadline && !common::reads::absent_or_read(&log).contains(resumed) {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    assert!(common::reads::absent_or_read(&log).contains(resumed), "{}", common::reads::read_for_a_message(&log));
}

#[test]
fn a_page_shows_what_the_daemon_tells_every_page() {
    use std::process::{Command, Stdio};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let app = common::reads::must_read(&root.join("dashboard/src/App.tsx"));
    assert!(app.contains("<DaemonNoticeBanner />"), "the page does not mount the banner for daemon-wide notices");
    let child = common::processes::Owned::adopt(Command::new("node").arg("dashboard/tests/daemon-notice.cjs").current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    let result = child.output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 1, "{said}");
    println!("{said}");
}

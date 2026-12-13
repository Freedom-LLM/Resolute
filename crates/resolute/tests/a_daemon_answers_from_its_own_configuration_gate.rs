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
fn a_daemon_answers_from_the_operators_configuration_and_not_from_the_directory_it_was_started_in() {
    let fixture = Fixture::new("daemon-own-configuration");
    fixture.write_config(
        "max_turns = 7\n\n[model]\nbackend = \"custom\"\nid = \"operator/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\n\
         api_key = \"sk-held-key-0001\"\n",
    );
    let started_in = fixture.project().join(".resolute");
    std::fs::create_dir_all(&started_in).unwrap();
    std::fs::write(started_in.join("config.toml"), "max_turns = 3\n").unwrap();
    let in_that_directory = fixture.cli(&["config", "get", "max_turns"]);
    assert!(
        in_that_directory.all().trim() == "3",
        "the control: a command run in that directory reads its project layer:\n{}",
        in_that_directory.all()
    );

    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let answer = ask(&socket, serde_json::json!({"type": "settings", "keys": ["max_turns"]}));
    assert_eq!(
        answer["data"]["settings"][0]["value"], 7,
        "the daemon answered a page from the project it happened to be started in: {answer}"
    );
}

#[test]
fn the_operators_own_data_directory_is_not_read_a_second_time_as_a_project() {
    let root = std::path::Path::new("/home/someone/.resolute");
    let from_home = resolute::config::load::Paths {
        system_dir: std::path::PathBuf::from("/etc/resolute"),
        user_dir: root.to_path_buf(),
        project_dir: root.to_path_buf(),
    };
    assert_eq!(from_home.dir(resolute::config::value::Layer::Project), None);
    let in_a_project = resolute::config::load::Paths {
        project_dir: std::path::PathBuf::from("/work/proj/.resolute"),
        ..from_home
    };
    assert_eq!(
        in_a_project.dir(resolute::config::value::Layer::Project),
        Some(std::path::Path::new("/work/proj/.resolute")),
        "the control: a project directory is still a project"
    );
}

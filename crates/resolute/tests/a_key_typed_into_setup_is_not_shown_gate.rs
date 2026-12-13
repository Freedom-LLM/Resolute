mod common;

#[path = "common/terminal.rs"]
mod terminal;

use common::{Fixture, processes};
use std::time::Duration;
use terminal::{Screen, a_terminal};

#[test]
fn gate_an_api_key_typed_at_a_terminal_is_not_echoed_back() {
    let fixture = Fixture::new("setup-key-hidden");
    let (leader, follower) = a_terminal();
    let held = processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["setup", "model"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(follower.try_clone().unwrap())
            .stdout(follower.try_clone().unwrap())
            .stderr(follower)
            .spawn()
            .expect("setup starts"),
    );
    let mut screen = Screen::on(leader);
    let wait = Duration::from_secs(20);
    screen.wait_for("Select [", wait);
    screen.type_in("1");
    screen.wait_for("Select your model provider", wait);
    screen.wait_for("Select [", wait);
    screen.type_in("9");
    screen.wait_for("Provider name", wait);
    screen.type_in("Example");
    screen.wait_for("Base URL", wait);
    screen.type_in("http://127.0.0.1:9/v1");
    screen.wait_for("secrets file", wait);
    screen.wait_for("Select [", wait);
    screen.type_in("2");
    screen.wait_for("API key", wait);
    let before_the_key = screen.said.len();
    std::thread::sleep(Duration::from_millis(300));
    screen.type_in("tk-typed-at-a-terminal-4471");
    screen.wait_for("model ID", wait);
    let said = screen.said;
    drop(held);
    println!("{said}");

    assert!(said.contains("API key"), "the walk never reached the key: {said}");
    assert!(
        !said[before_the_key..].contains("tk-typed-at-a-terminal-4471"),
        "the API key was shown on the terminal as it was typed: {said}"
    );
    assert!(!said.contains("will be visible"), "{said}");
}

mod common;

use common::{FakeProvider, Fixture, Reply};

fn install_mode(fixture: &Fixture, temperature: &str, edition: &str) {
    let dir = fixture.home().join("modes").join("steady");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[mode]\nname = \"steady\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\n\
             license = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = []\n\
             [sampling]\ntemperature = {temperature}\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("full.md"), format!("# Steady\n\nHold steady, {edition} edition.\n")).unwrap();
}

struct Ran {
    screen: String,
    requests: Vec<serde_json::Value>,
}

fn two_prompts(tag: &str, between: impl Fn(&Fixture)) -> Ran {
    let provider = FakeProvider::start_holding(
        vec![Reply::text("First."), Reply::text("Second.")],
        0,
        std::time::Duration::from_secs(3),
    );
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    install_mode(&fixture, "0.25", "first");
    let run = std::thread::scope(|scope| {
        let running = scope.spawn(|| fixture.cli_stdin(&["run", "--mode", "steady"], "first\nsecond\n"));
        let begun = std::time::Instant::now();
        while provider.requests().is_empty() && begun.elapsed() < std::time::Duration::from_secs(60) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        between(&fixture);
        running.join().unwrap()
    });
    let ran = Ran { screen: run.all(), requests: provider.requests() };
    assert!(ran.screen.contains("Second."), "the second turn did not run, so nothing is measured: {}", ran.screen);
    assert_eq!(ran.requests.len(), 2, "{}", ran.screen);
    assert_eq!(ran.requests[0]["temperature"], 0.25, "the control failed: the mode's temperature never reached the model: {}", ran.requests[0]);
    assert_eq!(
        ran.requests[1]["temperature"], 0.25,
        "the second turn did not run on the temperature of the mode the session loaded: {}",
        ran.requests[1]
    );
    ran
}

fn second_layer(ran: &Ran) -> String {
    ran.requests[1].to_string()
}

#[test]
fn the_control_an_untouched_mode_says_nothing() {
    let ran = two_prompts("modekept-control", |_| {});
    assert!(second_layer(&ran).contains("first edition"), "the control failed: the layer never reached the model");
    assert!(!ran.screen.contains("after this session loaded it"), "an untouched mode was said to have changed: {}", ran.screen);
}

#[test]
fn a_mode_edited_mid_session_is_kept_as_loaded_and_said() {
    let ran = two_prompts("modekept-edited", |fixture| install_mode(fixture, "0.75", "second"));
    assert!(second_layer(&ran).contains("first edition"), "the layer the session loaded was replaced: {}", second_layer(&ran));
    assert!(
        ran.screen.contains("Mode `steady` changed on disk after this session loaded it"),
        "the session kept the mode it loaded and did not say the disk had changed: {}",
        ran.screen
    );
}

#[test]
fn a_mode_removed_mid_session_is_kept_as_loaded_and_said() {
    let ran = two_prompts("modekept-removed", |fixture| {
        std::fs::remove_dir_all(fixture.home().join("modes").join("steady")).unwrap()
    });
    assert!(second_layer(&ran).contains("first edition"), "the layer the session loaded was dropped: {}", second_layer(&ran));
    assert!(
        ran.screen.contains("Mode `steady` was removed from disk after this session loaded it"),
        "the session kept the mode it loaded and did not say it was removed: {}",
        ran.screen
    );
}

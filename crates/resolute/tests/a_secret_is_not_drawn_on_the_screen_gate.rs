use std::path::PathBuf;

mod common;

use common::{FakeProvider, Fixture, Reply, processes};

const THE_RULE: &str = "a secret the operator configured is hidden everywhere it could be read, \
     and the screen a person watches is the most read of those places; a value redacted in the \
     log and in what the model is shown, and drawn in clear on the terminal, is not redacted";

const SECRET: &str = "PROBESECRETVALUEABCDEFG12345";

fn scratch_base() -> PathBuf {
    match std::env::var_os("RESOLUTE_GATE_SCRATCH") {
        Some(chosen) => {
            let root = PathBuf::from(chosen);
            let _ = std::fs::create_dir_all(&root);
            root
        }
        None => resolute::storage::scratch::root(),
    }
}

fn drive(tag: &str, command: &str) -> String {
    let fixture = Fixture::new(&format!("screen-secret-{tag}"));
    let home = fixture.home();
    let proj = fixture.project();

    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &format!(
                "{{\"command\":{}}}",
                serde_json::to_string(command).expect("json")
            ),
        ),
        Reply::text("done"),
    ]);
    std::fs::write(
        home.join("config.toml"),
        format!(
            "[secrets]\nprobe_secret = \"{SECRET}\"\n\n\
             [model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
             api_key = \"test-key-that-is-long-enough\"\n",
            provider.base_url()
        ),
    )
    .expect("config");

    let held = processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["run", common::ANSWERS_ON_STDIN, "go"])
            .current_dir(&proj)
            .env("RESOLUTE_HOME", &home)
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the binary did not run"),
    );
    let out = held.typed_output("n\n").expect("the binary did not finish");
    let screen = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    screen
}

#[test]
fn a_secret_in_a_tool_argument_is_not_drawn_where_a_person_is_watching() {
    let screen = drive("argument", &format!("true {SECRET}"));

    assert!(
        screen.contains("Bash"),
        "the run never reached the tool call, so nothing was drawn and this gate measured \
         nothing:\n{screen}"
    );
    assert!(
        !screen.contains(SECRET),
        "{THE_RULE}; the secret was drawn in clear on the terminal:\n{screen}"
    );
}

#[test]
fn control_an_ordinary_argument_is_still_drawn() {
    let screen = drive("ordinary", "true a-perfectly-ordinary-argument");

    assert!(
        screen.contains("a-perfectly-ordinary-argument"),
        "{THE_RULE}; an argument holding no secret was hidden too, so the operator cannot see \
         what the agent is about to run:\n{screen}"
    );
}

#[test]
fn the_screen_probe_stops_its_daemon_before_its_fixture_goes_away() {
    let tag=format!("lifetime{}",std::process::id());let screen=drive(&tag,"true a-perfectly-ordinary-argument");
    let leaked:Vec<_>=processes::suite_processes(common::BIN,&scratch_base()).into_iter().filter(|row|row.cwd.contains(&format!("screen-secret-{tag}-"))).collect();
    for row in &leaked {
        let cwd=row.cwd.trim_end_matches(" (deleted)");let root=std::path::Path::new(cwd).parent().unwrap();common::stop_fixture_daemon(&root.join("home"));let _=std::fs::remove_dir_all(root);
    }
    assert!(screen.contains("a-perfectly-ordinary-argument"));assert!(leaked.is_empty(),"the screen probe leaked its daemon: {leaked:?}");
}

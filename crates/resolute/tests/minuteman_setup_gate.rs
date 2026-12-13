#[path = "common/reads.rs"]
mod reads;

#[path = "common/processes.rs"]
mod processes;

use std::path::PathBuf;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

const BARE_KEY: &str = "9f2c4a17be0348d5a6c1e7b209f34d8e1c6a70b5";
const UNCONFIGURED: &str = "44d1e9c07ab3562f8e0d47b1c93a6528fd70e4a9";

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-setup-gate-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        Fixture { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn write_config(&self, text: &str) {
        std::fs::write(self.home().join("config.toml"), text).unwrap();
    }

    fn cli(&self, args: &[&str]) -> (String, bool) {
        let out = processes::Owned::adopt(Command::new(BIN)
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary did not start"))
            .output()
            .expect("the binary did not run");
        (
            String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr),
            out.status.success(),
        )
    }

    fn all_events(&self) -> String {
        let mut text = String::new();
        for entry in reads::absent_or_list(&self.home().join("sessions")) {
            text.push_str(&reads::absent_or_read(
                &entry.path().join("events.jsonl"),
            ));
        }
        text
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        processes::stop_daemon(&self.home());
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_configured_key_of_any_shape_never_reaches_the_event_log() {
    let fixture = Fixture::new("secrets");
    fixture.write_config(&format!(
        "[model]\nbackend = \"openai\"\nid = \"test/model\"\n\
         base_url = \"http://127.0.0.1:9\"\napi_key = \"{BARE_KEY}\"\n\
         [web.search]\nprovider = \"brave\"\napi_key = \"{BARE_KEY}x\"\n"
    ));

    let (_, _) = fixture.cli(&["run", BARE_KEY]);
    let events = fixture.all_events();
    assert!(
        !events.is_empty(),
        "no session was logged, so this test would pass against a build that logs nothing"
    );
    assert!(
        !events.contains(BARE_KEY),
        "a configured key reached the event log:\n{events}"
    );
    assert!(
        events.contains("REDACTED"),
        "the key vanished without being redacted, which is a different bug:\n{events}"
    );
}

#[test]
fn the_control_an_unconfigured_token_survives_the_same_round_trip() {
    let fixture = Fixture::new("control");
    fixture.write_config(
        "[model]\nbackend = \"openai\"\nid = \"test/model\"\n\
         base_url = \"http://127.0.0.1:9\"\napi_key = \"tk-configured-key-000000000000\"\n",
    );

    let (_, _) = fixture.cli(&["run", UNCONFIGURED]);
    let events = fixture.all_events();
    assert!(!events.is_empty(), "no session was logged");
    assert!(
        events.contains(UNCONFIGURED),
        "an unconfigured token was redacted too, so the test above is not \
         measuring the configured-secret redactor:\n{events}"
    );
}

#[test]
fn the_marker_never_holds_a_key_and_the_secrets_file_is_the_only_place_one_lands() {
    let fixture = Fixture::new("marker");
    fixture.write_config(&format!(
        "[model]\nbackend = \"openai\"\nid = \"test/model\"\napi_key = \"{BARE_KEY}\"\n"
    ));
    let (_, _) = fixture.cli(&["doctor"]);

    let marker = fixture.home().join("setup-state.toml");
    let text = reads::absent_or_read(&marker);
    assert!(!text.contains(BARE_KEY), "the marker holds a key: {text}");
    let (shown, _) = fixture.cli(&["config", "show"]);
    assert!(
        !shown.contains(BARE_KEY),
        "`config show` printed a live key:\n{shown}"
    );
}

#[test]
fn doctor_reports_a_walkthrough_that_never_ran() {
    let fixture = Fixture::new("doctor");
    fixture.write_config("[model]\nbackend = \"openai\"\nid = \"test/model\"\n");

    let (text, _) = fixture.cli(&["doctor"]);
    assert!(text.contains("Walkthrough"), "no walkthrough row:\n{text}");
    assert!(text.contains("never run"), "{text}");

    std::fs::write(
        fixture.home().join("setup-state.toml"),
        "version = \"0.8.2-RC1\"\ndone = [\"model\"]\nhanded_off = true\n",
    )
    .unwrap();
    let (text, _) = fixture.cli(&["doctor"]);
    assert!(text.contains("stopped part-way"), "{text}");
    assert!(text.contains("health check"), "{text}");

    std::fs::write(
        fixture.home().join("setup-state.toml"),
        "version = \"0.8.2-RC1\"\ndone = [\"model\", \"systemd\", \"doctor\"]\n\
         handed_off = true\n",
    )
    .unwrap();
    let (text, _) = fixture.cli(&["doctor"]);
    assert!(
        text.contains("Walkthrough") && text.contains("Complete"),
        "{text}"
    );
}

#[test]
fn minuteman_ships_in_the_box_and_is_listed_without_being_installed() {
    let fixture = Fixture::new("listed");
    fixture.write_config("[model]\nbackend = \"openai\"\nid = \"test/model\"\n");

    let (text, ok) = fixture.cli(&["agent", "list"]);
    assert!(ok, "`agent list` failed:\n{text}");
    assert!(
        text.contains("minuteman"),
        "the default agent is not listed on a fresh install:\n{text}"
    );
}

#[test]
fn the_agent_flag_is_refused_by_name_when_there_is_no_such_agent() {
    let fixture = Fixture::new("noagent");
    fixture.write_config("[model]\nbackend = \"openai\"\nid = \"test/model\"\n");

    let (text, ok) = fixture.cli(&["run", "--agent", "nobody-by-that-name", "hi"]);
    assert!(!ok, "an unknown agent must not start a session:\n{text}");
    assert!(text.contains("nobody-by-that-name"), "{text}");
    assert!(
        text.contains("minuteman"),
        "the refusal does not say which agents exist:\n{text}"
    );
}

#[test]
fn a_session_started_as_an_agent_says_so() {
    let fixture = Fixture::new("asagent");
    fixture.write_config(
        "[model]\nbackend = \"openai\"\nid = \"test/model\"\n\
         base_url = \"http://127.0.0.1:9\"\napi_key = \"tk-test-000000000000000000\"\n",
    );

    let project = fixture.project().display().to_string();
    let (granted, ok) = fixture.cli(&["agent", "access", "grant", "minuteman", "--projects", &project]);
    assert!(ok, "the shipped agent could not be granted the project:\n{granted}");

    let (text, _) = fixture.cli(&["run", "--agent", "minuteman", "hello"]);
    assert!(
        text.contains("Running as agent `minuteman`"),
        "the session did not say which identity it runs as:\n{text}"
    );
    assert!(
        !fixture.all_events().is_empty(),
        "the agent session wrote no log at all"
    );

    let plain = Fixture::new("asplain");
    plain.write_config("[model]\nbackend = \"openai\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9\"\napi_key = \"tk-offline-test-value\"\n");
    let (text, _) = plain.cli(&["run", "hello"]);
    assert!(
        !text.contains("Running as agent"),
        "a plain session claimed an agent identity:\n{text}"
    );
}

#[test]
fn the_default_agent_is_registered_and_findable_by_name() {
    let fixture = Fixture::new("status");
    fixture.write_config("[model]\nbackend = \"openai\"\nid = \"test/model\"\n");

    let (shown, ok) = fixture.cli(&["agent", "status", "minuteman"]);
    assert!(ok, "the shipped agent has no status:\n{shown}");
    assert!(shown.contains("minuteman"), "{shown}");
    assert!(
        shown.contains("setup and general assistance"),
        "the status does not show the shipped role:\n{shown}"
    );
}

#[test]
fn the_setup_probe_stops_its_daemon_before_deleting_the_home() {
    let fixture=Fixture::new("lifetime");let home=fixture.home();let root=fixture.root.display().to_string();
    fixture.write_config("[model]\nbackend = \"openai\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9\"\napi_key = \"tk-offline-test-value\"\n");
    let _=fixture.cli(&["run","hello"]);let measured=!fixture.all_events().is_empty();drop(fixture);
    let leaked:Vec<_>=processes::suite_processes(BIN,&resolute::storage::scratch::root()).into_iter().filter(|row|row.cwd.contains(&root)).collect();processes::stop_daemon(&home);
    assert!(measured,"the control: no session ran");assert!(leaked.is_empty(),"the setup probe leaked its daemon: {leaked:?}");
}

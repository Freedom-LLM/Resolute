mod common;

use common::{FakeProvider, Fixture, Reply};

struct Rig {
    fixture: Fixture,
    configured: FakeProvider,
    stored: FakeProvider,
}

fn rig(tag: &str) -> Rig {
    let configured = FakeProvider::start(vec![Reply::text("From the configured model.")]);
    let stored = FakeProvider::start(vec![Reply::text("From the stored model.")]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/configured\"\nbase_url = \"{}\"\n\
         api_key = \"fixture-key\"\n\n\
         [providers.custom]\nbase_url = \"{}\"\napi_key = \"fixture-key\"\n",
        configured.base_url(),
        stored.base_url(),
    ));
    let added = fixture.cli(&["models", "add", "--backend", "custom", "--id", "test/stored"]);
    assert!(added.ok, "the stored model was not added: {}", added.all());
    Rig {
        fixture,
        configured,
        stored,
    }
}

#[test]
fn a_session_starts_on_the_model_chosen_as_default() {
    let rig = rig("defaultmodel-chosen");
    let before = rig.stored.requests().len();
    let chose = rig.fixture.cli(&["models", "default", "test/stored"]);
    assert!(chose.ok, "{}", chose.all());

    let said = rig.fixture.cli(&["models", "default"]);
    assert!(said.stdout.contains("`test/stored`"), "{}", said.all());

    let run = rig.fixture.cli(&["run", "hello"]);
    assert!(run.ok, "{}", run.all());
    assert!(
        rig.stored.requests().len() > before,
        "the session did not reach the default model:\n{}",
        run.all()
    );
    assert!(
        rig.configured.requests().is_empty(),
        "the session went to `[model]` instead of the default"
    );
}

#[test]
fn model_on_the_command_line_still_chooses_for_one_run() {
    let rig = rig("defaultmodel-flag");
    assert!(rig.fixture.cli(&["models", "default", "test/stored"]).ok);
    let run = rig.fixture.cli(&["run", "--model", "test/configured", "hello"]);
    assert!(run.ok, "{}", run.all());
    assert!(
        !rig.configured.requests().is_empty(),
        "--model did not override the default:\n{}",
        run.all()
    );
}

#[test]
fn a_default_this_machine_does_not_have_is_refused_or_said() {
    let rig = rig("defaultmodel-missing");
    let config = rig.fixture.home().join("config.toml");
    let before = std::fs::read_to_string(&config).unwrap();
    let refused = rig.fixture.cli(&["models", "default", "test/nowhere"]);
    assert_eq!(refused.code, Some(5), "{}", refused.all());
    assert_eq!(std::fs::read_to_string(&config).unwrap(), before, "a refused default was written");
    let typed = rig.fixture.cli(&["config", "set", "starting_model", "test/nowhere"]);
    assert!(!typed.ok, "config set took a starting model this machine does not have");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), before, "config set wrote it anyway");

    assert!(rig.fixture.cli(&["models", "default", "test/stored"]).ok);
    assert!(rig.fixture.cli(&["models", "remove", "test/stored"]).ok);
    let run = rig.fixture.cli(&["run", "hello"]);
    assert!(
        run.all().contains("neither in the model store nor"),
        "a default that is gone was not said:\n{}",
        run.all()
    );
    assert!(
        !rig.configured.requests().is_empty(),
        "the session did not fall back to `[model]`:\n{}",
        run.all()
    );
}

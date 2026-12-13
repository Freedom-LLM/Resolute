mod common;

use common::{FakeProvider, Fixture, Reply};

fn yours(provider: &FakeProvider, backend: &str) -> String {
    format!(
        "[model]\nbackend = \"{backend}\"\nid = \"test/model\"\napi_key = \"test-key\"\n\n\
         [providers.groq]\nlabel = \"Groq\"\nbase_url = \"{}\"\nadapter = \"openai_compat\"\n",
        provider.base_url()
    )
}

#[test]
fn a_session_on_a_provider_you_configured_reaches_its_endpoint() {
    let fixture = Fixture::new("own-provider-run");
    let provider = FakeProvider::start(vec![Reply::text("Hello from yours.")]);
    fixture.write_config(&yours(&provider, "groq"));
    let run = fixture.cli_stdin(&["run", "--no-setup", "say hello"], "");
    assert!(
        !provider.requests().is_empty(),
        "a session whose backend is a provider you configured never reached its endpoint:\n{}",
        run.all()
    );
}

#[test]
fn control_a_backend_that_is_neither_listed_nor_yours_is_refused_with_the_way_to_add_it() {
    let fixture = Fixture::new("own-provider-absent");
    let provider = FakeProvider::start(vec![Reply::text("unreached")]);
    fixture.write_config(&yours(&provider, "nonesuch"));
    let run = fixture.cli_stdin(&["run", "--no-setup", "say hello"], "");
    assert!(provider.requests().is_empty(), "a backend nobody configured was reached:\n{}", run.all());
    assert!(
        !run.ok && run.all().contains("nonesuch"),
        "a backend that is on no list was not refused by name:\n{}",
        run.all()
    );
}

#[test]
fn models_add_takes_the_name_of_a_provider_you_configured() {
    let fixture = Fixture::new("own-provider-models-add");
    let provider = FakeProvider::start(vec![]);
    fixture.write_config(&yours(&provider, "groq"));
    let added = fixture.cli(&["models", "add", "--backend", "groq", "--id", "vendor/own-model", "--window", "8192", "--name", "own"]);
    assert!(added.ok, "a provider you configured was refused as a backend:\n{}", added.all());
    let refused = fixture.cli(&["models", "add", "--backend", "nonesuch", "--id", "vendor/other", "--window", "8192", "--name", "other"]);
    assert!(
        !refused.ok && refused.all().contains("groq"),
        "the control: a name nobody configured was taken, or the refusal does not offer yours:\n{}",
        refused.all()
    );
}

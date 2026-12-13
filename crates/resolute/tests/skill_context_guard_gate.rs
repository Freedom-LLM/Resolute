mod common;

use common::{FakeProvider, Fixture, Reply};

fn install_skill(fixture: &Fixture, name: &str, bytes: usize) {
    let dir = fixture.home().join("skills").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[skill]\nname = \"{name}\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n\
             summary = \"Triages a repository.\"\n\
             when_to_use = \"When a repository needs triaging.\"\n\
             index_line = \"{name}: triages a repo\"\n"
        ),
    )
    .unwrap();
    let body = format!(
        "# {name}\nTRIAGE-MARKER-ALPHA\n{}",
        "filler word ".repeat(bytes)
    );
    std::fs::write(dir.join("instructions.md"), body).unwrap();
}

fn config(fixture: &Fixture, provider: &FakeProvider, window: u32) {
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{url}\"\n\
         api_key = \"tk-gate-skillguard-0001\"\n\n\
         [providers.testprov]\nbase_url = \"{url}\"\napi_key = \"operator-key\"\n",
        url = provider.base_url(),
    ));
    let dir = fixture.home().join("models").join("test_model");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.toml"),
        format!(
            "[model]\nid = \"test/model\"\nname = \"test\"\nbackend = \"openai_compat\"\n\
             license_class = \"open_weights\"\n\n\
             [connection]\nconfig_key = \"testprov\"\n\n\
             [context]\nwindow = {window}\n\n\
             [capabilities]\ninstruction_tier = \"high\"\n"
        ),
    )
    .unwrap();
}

#[test]
fn gate_a_skill_whose_instructions_will_not_fit_is_refused_and_told_what_to_do() {
    let fixture = Fixture::new("skillguard-toobig");
    install_skill(&fixture, "repo-triage", 7_000);
    let provider = FakeProvider::start(vec![
        Reply::tool("skill__repo-triage", "{}"),
        Reply::text("It would not load."),
    ]);
    config(&fixture, &provider, 20_000);

    let run = fixture.cli_stdin(&["run", "triage the repo"], "");
    let screen = run.all();

    assert!(
        screen.contains("instructions too large for current context"),
        "the invocation was not refused:\n{screen}"
    );
    assert!(
        screen.contains("spawn-mode skill"),
        "the operator was refused and not told the way out:\n{screen}"
    );
    assert!(
        !provider
            .requests()
            .iter()
            .any(|r| r.to_string().contains("TRIAGE-MARKER-ALPHA")),
        "the instructions reached the model anyway, which is the silent context \
         overflow this guard exists to prevent"
    );
}

#[test]
fn control_the_same_skill_loads_when_the_window_has_room() {
    let fixture = Fixture::new("skillguard-fits");
    install_skill(&fixture, "repo-triage", 7_000);
    let provider = FakeProvider::start(vec![
        Reply::tool("skill__repo-triage", "{}"),
        Reply::text("Loaded it."),
    ]);
    config(&fixture, &provider, 200_000);

    let run = fixture.cli_stdin(&["run", "triage the repo"], "");
    let screen = run.all();

    assert!(
        !screen.contains("instructions too large"),
        "the same skill was refused in a window with room for it:\n{screen}"
    );
    assert!(
        provider
            .requests()
            .iter()
            .any(|r| r.to_string().contains("TRIAGE-MARKER-ALPHA")),
        "the skill's instructions never reached the model, so the refusal test \
         above is measuring a broken skill path rather than the guard:\n{screen}"
    );
}

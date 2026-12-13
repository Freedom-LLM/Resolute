mod common;

use common::{Billing, FakeProvider, Fixture, Reply};

const CREDITS: &str = r#"{"data":{"total_credits":10.0,"total_usage":1.0}}"#;
const KEY: &str = r#"{"data":{"label":"figures","usage":1.0,"limit":null,"is_free_tier":false}}"#;

fn provider() -> FakeProvider {
    FakeProvider::start_with_billing(
        (0..4).map(|_| Reply::text("Done.")).collect(),
        Billing { credits: Ok(CREDITS.to_string()), key: Ok(KEY.to_string()) },
    )
}

fn two_tables(fixture: &Fixture, model_table: &FakeProvider, provider_table: &FakeProvider, model_id: &str) {
    fixture.write_config(&format!(
        "[model]\nbackend = \"openrouter\"\nid = \"{model_id}\"\nbase_url = \"{}\"\napi_key = \"key-of-the-model-table\"\n\n\
         [providers.openrouter]\nbase_url = \"{}\"\napi_key = \"key-of-the-provider-table\"\n",
        model_table.base_url(),
        provider_table.base_url()
    ));
}

#[test]
fn an_id_the_model_table_serves_is_reached_through_it_by_every_command() {
    let fixture = Fixture::new("one-id-one-route");
    let (model_table, provider_table) = (provider(), provider());
    two_tables(&fixture, &model_table, &provider_table, "maker/served");

    let added = fixture.cli(&["models", "add", "--backend", "openrouter", "--id", "maker/served", "--window", "200000"]);
    let listed = fixture.cli(&["models", "list"]);
    let session = fixture.cli(&["run", "--model", "maker/served", "say done"]);
    let balance = fixture.cli(&["usage", "--balance"]);
    println!("add:\n{}\nlist:\n{}\nbalance:\n{}", added.all(), listed.all(), balance.all());

    assert!(added.ok, "{}", added.all());
    assert!(added.all().contains(&format!("address:       {} (from [model])", model_table.base_url())), "models add reported a route the session does not take: {}", added.all());
    assert!(!added.all().contains(&provider_table.base_url()), "models add named the provider table's address for an id [model] serves: {}", added.all());
    assert!(added.all().contains("key:           model.api_key"), "models add named another key than the one the session sends: {}", added.all());
    assert!(added.all().contains("sessions on it use [model]'s address and key") && added.all().contains("(manifest kept)"), "models add did not say plainly who serves the id: {}", added.all());
    assert!(listed.all().contains("sessions on it use [model]'s address and key"), "the listing did not say who serves the id: {}", listed.all());

    assert!(session.all().contains("Done."), "the session did not run: {}", session.all());
    assert!(!model_table.requests().is_empty(), "the session did not reach [model]'s address");
    assert!(provider_table.requests().is_empty(), "the session reached the provider table's address for an id [model] serves");

    assert!(balance.ok, "{}", balance.all());
    let asked = model_table.billing_requests();
    assert!(!asked.is_empty(), "the balance did not ask [model]'s address: {}", balance.all());
    assert!(asked.iter().all(|(_, auth)| auth.contains("key-of-the-model-table")), "the balance asked with another key than the session's: {asked:?}");
    assert!(provider_table.billing_requests().is_empty(), "the balance asked the provider table for an id [model] serves");
}

#[test]
fn control_a_model_only_a_manifest_names_is_reached_through_its_provider_table() {
    let fixture = Fixture::new("one-id-manifest-only");
    let (model_table, provider_table) = (provider(), provider());
    two_tables(&fixture, &model_table, &provider_table, "maker/setup");

    let added = fixture.cli(&["models", "add", "--backend", "openrouter", "--id", "maker/added", "--window", "200000"]);
    let session = fixture.cli(&["run", "--model", "maker/added", "say done"]);
    let balance = fixture.cli(&["usage", "--balance"]);
    println!("add:\n{}\nbalance:\n{}", added.all(), balance.all());

    assert!(added.all().contains(&format!("address:       {} (from [providers.openrouter])", provider_table.base_url())), "{}", added.all());
    assert!(!added.all().contains("sessions on it use [model]"), "{}", added.all());
    assert!(session.all().contains("Done."), "{}", session.all());
    assert!(!provider_table.requests().is_empty() && model_table.requests().is_empty(), "a manifest-only model left its provider table's address");
    assert!(balance.ok, "{}", balance.all());
    assert!(!provider_table.billing_requests().is_empty() && model_table.billing_requests().is_empty(), "a manifest-only model's balance left its provider table");
}

fn a_parent_and_its_child(fixture: &Fixture, model_table: &FakeProvider, provider_table: &FakeProvider) {
    two_tables(fixture, model_table, provider_table, "maker/served");
    let mut config = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
    config.push_str("\n[[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n");
    fixture.write_config(&config);
    let added = fixture.cli(&["models", "add", "--backend", "openrouter", "--id", "maker/served", "--window", "200000"]);
    assert!(added.ok, "the control failed: the manifest was not installed: {}", added.all());
}

fn the_child_asked(model_table: &FakeProvider, said: &str) -> bool {
    model_table.requests().iter().any(|request| request.to_string().contains(said))
}

#[test]
fn a_child_spawned_on_an_id_the_model_table_serves_is_reached_through_it() {
    let fixture = Fixture::new("one-id-spawn");
    let model_table = FakeProvider::start(vec![
        Reply::tool("Spawn", &serde_json::json!({"goal": "count the files", "model": "maker/served", "wait": true}).to_string()),
        Reply::text("REPORT: counted."),
        Reply::text("Done."),
    ]);
    let provider_table = FakeProvider::start(vec![Reply::text("REPORT: counted."), Reply::text("Done.")]);
    a_parent_and_its_child(&fixture, &model_table, &provider_table);
    let run = fixture.cli(&["run", "--no-setup", "get a second opinion"]);
    println!("run:\n{}", run.all());
    assert!(model_table.requests().len() >= 2 || !provider_table.requests().is_empty(), "the control failed: no child asked any model:\n{}", run.all());
    assert!(provider_table.requests().is_empty(), "a child spawned on an id [model] serves reached the provider table's address and key:\n{:?}", provider_table.requests());
    assert!(the_child_asked(&model_table, "count the files"), "the child never reached [model]'s address:\n{}", run.all());
}

#[test]
fn a_skill_child_on_an_id_the_model_table_serves_is_reached_through_it() {
    let fixture = Fixture::new("one-id-skill-child");
    let model_table = FakeProvider::start(vec![Reply::text("The child found nothing."), Reply::text("Noted.")]);
    let provider_table = FakeProvider::start(vec![Reply::text("The child found nothing."), Reply::text("Noted.")]);
    a_parent_and_its_child(&fixture, &model_table, &provider_table);
    let dir = fixture.home().join("skills").join("reviewer");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[skill]\nname = \"reviewer\"\nversion = \"1.0.0\"\nsummary = \"Review notes\"\nwhen_to_use = \"When reviewing a diff\"\n\
         license = \"AGPL-3.0\"\nuser_invocable = true\nmodel_invocable = true\n\n[execution]\ncontext = \"spawn\"\nmodel = \"maker/served\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("instructions.md"), "# Review\n\nRead every changed line.\n").unwrap();
    let run = fixture.cli_stdin(&["run"], "/reviewer check src/lib.rs\n");
    println!("run:\n{}", run.all());
    assert!(!model_table.requests().is_empty() || !provider_table.requests().is_empty(), "the control failed: the skill child asked no model:\n{}", run.all());
    assert!(provider_table.requests().is_empty(), "a skill child on an id [model] serves reached the provider table's address and key:\n{:?}", provider_table.requests());
    assert!(the_child_asked(&model_table, "check src/lib.rs"), "the skill child never reached [model]'s address:\n{}", run.all());
}

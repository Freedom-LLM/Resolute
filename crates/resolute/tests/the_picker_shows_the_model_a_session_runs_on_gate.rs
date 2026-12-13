fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = resolute::storage::scratch::root().join(format!(
        "picker-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a working directory");
    dir
}

fn a_config(dir: &std::path::Path, body: &str) -> resolute::config::Config {
    let held = dir.join("config");
    std::fs::create_dir_all(&held).expect("a configuration directory");
    std::fs::write(held.join("config.toml"), body).expect("a configuration");
    let nowhere = dir.join("nothing-here");
    resolute::config::load(&resolute::config::load::Paths {
        system_dir: nowhere.clone(),
        user_dir: held,
        project_dir: nowhere,
    })
    .unwrap_or_else(|err| panic!("the configuration must load:\n{err}"))
}

fn rows(value: &serde_json::Value) -> Vec<serde_json::Value> {
    value["models"]
        .as_array()
        .expect("a list of models")
        .clone()
}

#[test]
fn a_model_the_configuration_names_is_one_the_picker_can_show() {
    let dir = scratch("configured");
    let layout = resolute::storage::Layout::at(dir.join("home"));
    let config = a_config(
        &dir,
        "[model]\nbackend = \"custom\"\nid = \"a-model\"\nbase_url = \"http://127.0.0.1:1/v1\"\n",
    );

    let answered = resolute::daemon::models::installed(&layout, Some(&config));
    assert_eq!(answered["chosen"], "a-model");
    let listed = rows(&answered);
    assert_eq!(
        listed.len(),
        1,
        "a reply names a chosen model and lists none, so the picker says no model is \
         installed while a session runs on one: {answered}"
    );
    assert_eq!(listed[0]["id"], "a-model");
    assert_eq!(
        listed[0]["name"], "a-model",
        "the row carries no name, so the picker has nothing to put on its own button"
    );
    assert_eq!(
        listed[0]["backend"], "custom",
        "the row does not say what serves the model, so the picker cannot tell one \
         backend from another"
    );
    assert_eq!(
        listed[0]["from_configuration"], true,
        "a model the configuration names is offered as one the installation carries, \
         so nothing can tell the operator where it came from"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn control_a_configuration_that_names_no_model_lists_none() {
    let dir = scratch("none");
    let layout = resolute::storage::Layout::at(dir.join("home"));
    let config = a_config(&dir, "max_turns = 3\n");

    let answered = resolute::daemon::models::installed(&layout, Some(&config));
    assert_eq!(answered["chosen"], "");
    assert!(
        rows(&answered).is_empty(),
        "a row was made for a model nothing names, so the walk above would pass over \
         a reply that invents one: {answered}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_model_that_is_both_installed_and_chosen_is_listed_once() {
    let dir = scratch("both");
    let layout = resolute::storage::Layout::at(dir.join("home"));
    let manifest = resolute::gateway::manifest::Manifest {
        id: "a-model".into(),
        name: "A Model".into(),
        description: None,
        backend: "openai_compat".into(),
        license_class: "open".into(),
        added_at: None,
        added_by: None,
        config_key: "custom".into(),
        sampling: resolute::gateway::manifest::Sampling {
            temperature: None,
            max_tokens: None,
            top_p: None,
        },
        window: 128_000,
        oversized_threshold: None,
        ingestion_stub_bytes: None,
        pruning_threshold: None,
        compaction_threshold: None,
        tool_calls: None,
        vision: None,
        instruction_tier: resolute::gateway::manifest::InstructionTier::Medium,
        fallback: resolute::gateway::manifest::Fallback::default(),
        unknown_fields: Vec::new(),
    };
    resolute::gateway::store::write(&layout.models(), &manifest).expect("the manifest is written");

    let config = a_config(&dir, "[model]\nbackend = \"custom\"\nid = \"a-model\"\n");
    let answered = resolute::daemon::models::installed(&layout, Some(&config));
    let listed = rows(&answered);
    assert_eq!(
        listed.len(),
        1,
        "a model named by both the installation and the configuration is offered \
         twice, so the picker shows one model as two: {answered}"
    );
    assert_eq!(
        listed[0]["from_configuration"], false,
        "a model the installation carries is marked as one only the configuration \
         names"
    );
    assert_eq!(listed[0]["name"], "A Model");

    let _ = std::fs::remove_dir_all(&dir);
}

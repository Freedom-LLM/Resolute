use resolute::config::load::{CONFIG_FILE, CONFIG_OVERRIDE_VAR, Paths};
use resolute::storage::Layout;
use resolute::storage::perms::Policy;

fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = resolute::storage::scratch::root().join(format!(
        "{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn write(at: &std::path::Path, text: &str) {
    std::fs::create_dir_all(at).expect("a layer directory");
    std::fs::write(at.join(CONFIG_FILE), text).expect("a layer");
}

#[test]
fn a_project_wins_a_key_it_may_set_and_is_refused_the_operators_sandbox() {
    assert!(
        std::env::var_os(CONFIG_OVERRIDE_VAR).is_none(),
        "{CONFIG_OVERRIDE_VAR} redirects the user layer, so nothing measured here \
         would be about the layering"
    );
    let dir = scratch("acceptance-layering");
    let paths = Paths {
        system_dir: dir.join("system"),
        user_dir: dir.join("user"),
        project_dir: dir.join("project"),
    };
    write(&paths.system_dir, "max_turns = 10\nsandbox = true\n");
    write(&paths.user_dir, "max_turns = 20\n");
    write(&paths.project_dir, "max_turns = 5\nsandbox = false\n");

    let config = resolute::config::load(&paths).expect("three readable layers");
    let turns = config.get("max_turns").and_then(|e| e.node.as_integer());
    let sandbox = config.get("sandbox").and_then(|e| e.node.as_bool());
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(
        turns,
        Some(5),
        "the highest layer that may set this key did not win"
    );
    assert_eq!(
        sandbox,
        Some(true),
        "a project's own config.toml switched off the sandbox, which is the \
         operator's and not a repository's"
    );
}

#[test]
fn a_first_run_into_an_empty_home_writes_a_config_this_binary_reads_without_complaint() {
    assert!(
        std::env::var_os(CONFIG_OVERRIDE_VAR).is_none(),
        "{CONFIG_OVERRIDE_VAR} redirects the user layer, so what loads here would \
         not be what a first run wrote"
    );
    let dir = scratch("acceptance-first-run");
    let home = dir.join("home");
    let layout = Layout::at(&home);

    let outcome =
        resolute::setup::silent::run(&layout, Policy::new(0o600)).expect("a first run completes");
    assert!(
        outcome.wrote_config,
        "a first run into an empty home wrote no config.toml"
    );
    assert!(
        !outcome.created_dirs.is_empty(),
        "a first run into an empty home created no directories"
    );

    let paths = Paths {
        system_dir: dir.join("no-system"),
        user_dir: home.clone(),
        project_dir: dir.join("no-project"),
    };
    let config = resolute::config::load(&paths).expect("the config a first run writes loads");
    let warnings: Vec<String> = config.warnings().map(|w| w.to_string()).collect();
    let _ = std::fs::remove_dir_all(&dir);

    assert!(
        warnings.is_empty(),
        "the config a first run writes warns the operator on the very next load: {}",
        warnings.join("; ")
    );
}

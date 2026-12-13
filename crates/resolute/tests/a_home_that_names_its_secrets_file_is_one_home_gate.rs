mod common;

#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use std::path::{Path, PathBuf};

use common::Fixture;

const VALUE: &str = "tk-or-v1-declared-4417";
const NAMED: &str = "creds.toml";

fn a_home_that_names_its_file(fixture: &Fixture) {
    fixture.write_config(&format!(
        "secrets_file = \"{NAMED}\"\n[model]\napi_key = \"secrets:openrouter.api_key\"\n"
    ));
    std::fs::write(
        fixture.home().join(NAMED),
        format!("[openrouter]\napi_key = \"{VALUE}\"\n"),
    )
    .expect("the declared secrets file");
}

#[test]
fn a_bare_name_is_read_from_the_home_and_not_from_wherever_the_command_was_run() {
    let fixture = Fixture::new("declared-secrets-load");
    a_home_that_names_its_file(&fixture);

    let asked = fixture.cli(&["config", "get", "model.api_key"]).all();
    assert!(
        !asked.contains("which is not there"),
        "the loader looked for `{NAMED}` somewhere other than the home that named it, \
         and the file is sitting beside config.toml:\n{asked}"
    );
    assert!(
        asked.contains("secrets:openrouter.api_key"),
        "the reference is not named back:\n{asked}"
    );
    assert!(
        !asked.contains("empty") && !asked.contains("missing"),
        "the credential in `{NAMED}` did not resolve, so a home that names its own \
         secrets file cannot authenticate:\n{asked}"
    );
    assert!(!asked.contains(VALUE), "the value was printed:\n{asked}");
}

#[test]
fn control_a_home_that_names_nothing_still_reads_the_default_file() {
    let fixture = Fixture::new("default-secrets-load");
    fixture.write_config("[model]\napi_key = \"secrets:openrouter.api_key\"\n");
    std::fs::write(
        fixture.home().join("secrets.toml"),
        format!("[openrouter]\napi_key = \"{VALUE}\"\n"),
    )
    .expect("the default secrets file");

    let asked = fixture.cli(&["config", "get", "model.api_key"]).all();
    assert!(
        !asked.contains("empty") && !asked.contains("missing"),
        "the default file stopped resolving, so this gate's other half proves nothing \
         about a declared name:\n{asked}"
    );
}

#[test]
fn every_writer_and_every_reader_is_given_the_same_path() {
    let fixture = Fixture::new("declared-secrets-one-path");
    a_home_that_names_its_file(&fixture);
    let home = fixture.home();
    let declared = home.join(NAMED);

    let layout = resolute::storage::Layout::at(&home);
    assert_eq!(
        layout.secrets(),
        declared,
        "the layout every writer in the product asks answers a file the loader does \
         not read"
    );

    let held = resolute::config::load(&resolute::config::load::Paths {
        system_dir: fixture.root.join("nothing-here"),
        user_dir: home.clone(),
        project_dir: fixture.root.join("nothing-here"),
    })
    .unwrap_or_else(|err| panic!("the configuration must load:\n{err}"));
    assert_eq!(
        resolute::daemon::models::credential_destination(&layout, Some(&held)),
        declared,
        "the daemon writes a credential somewhere the loader does not read"
    );

    assert_eq!(
        resolute::config::secrets_file_for(&home),
        declared,
        "the resolver does not answer for the home it was given"
    );
}

#[test]
fn the_resolver_answers_for_the_home_it_is_given_and_not_for_the_ambient_one() {
    let mine = Fixture::new("declared-secrets-mine");
    a_home_that_names_its_file(&mine);
    let theirs = Fixture::new("declared-secrets-theirs");
    theirs.write_config("[model]\nid = \"x\"\n");

    assert_eq!(
        resolute::config::secrets_file_for(&theirs.home()),
        theirs.home().join("secrets.toml"),
        "a home that names nothing was answered from another home's configuration"
    );
    assert_eq!(
        resolute::config::secrets_file_for(&mine.home()),
        mine.home().join(NAMED),
        "a home that names its own file was answered from somewhere else"
    );
}

#[test]
fn an_absolute_or_tilde_name_is_kept_as_written_and_a_bare_one_is_not() {
    use resolute::config::load::secrets_path;
    let home = Path::new("/srv/a-home");

    assert_eq!(secrets_path(home, None), home.join("secrets.toml"));
    assert_eq!(secrets_path(home, Some("  ")), home.join("secrets.toml"));
    assert_eq!(secrets_path(home, Some(NAMED)), home.join(NAMED));
    assert_eq!(
        secrets_path(home, Some("../shared/creds.toml")),
        home.join("../shared/creds.toml"),
        "a relative name was resolved against something other than the home"
    );
    assert_eq!(
        secrets_path(home, Some("/etc/resolute/creds.toml")),
        PathBuf::from("/etc/resolute/creds.toml"),
        "an absolute name was moved under the home"
    );
    if let Some(user) = std::env::var_os("HOME") {
        assert_eq!(
            secrets_path(home, Some("~/creds.toml")),
            PathBuf::from(user).join("creds.toml"),
            "a tilde name was not expanded, or was moved under the home"
        );
    }
}

#[test]
fn a_declared_file_is_held_out_of_a_plain_export_and_named_in_what_is_said() {
    let fixture = Fixture::new("declared-secrets-export");
    a_home_that_names_its_file(&fixture);
    let archive = fixture.root.join("plain.tar");

    let run = fixture.cli(&["export", archive.to_str().expect("a path")]);
    assert!(
        run.ok,
        "a plain export of a home that names its own secrets file was refused:\n{}",
        run.all()
    );
    let said = run.all();
    assert!(
        said.contains(NAMED),
        "the export does not name the file it left out, so the operator is told about \
         a file this home does not have:\n{said}"
    );

    let entries = resolute::storage::archive::read(
        std::fs::File::open(&archive).expect("the archive was written"),
    )
    .expect("the archive reads back");
    assert!(
        !entries.iter().any(|e| e.path == Path::new(NAMED)),
        "the credential file went into a plain export"
    );
    assert!(
        entries.iter().any(|e| e.path == Path::new("config.toml")),
        "the export carried nothing, so finding no credential in it proves nothing"
    );
}

#[test]
fn a_declared_file_is_in_an_export_that_asked_for_it() {
    let fixture = Fixture::new("declared-secrets-export-with");
    a_home_that_names_its_file(&fixture);
    let archive = fixture.root.join("full.tar");

    let run = fixture.cli(&[
        "export",
        archive.to_str().expect("a path"),
        "--with-secrets",
    ]);
    assert!(run.ok, "`--with-secrets` was refused:\n{}", run.all());

    let entries = resolute::storage::archive::read(
        std::fs::File::open(&archive).expect("the archive was written"),
    )
    .expect("the archive reads back");
    assert!(
        entries.iter().any(|e| e.path == Path::new(NAMED)),
        "`--with-secrets` left the credential file out, so the exclusion is keyed on \
         something other than the name this home uses"
    );
}

#[test]
fn the_tool_guard_refuses_a_write_to_the_file_the_configuration_names() {
    let fixture = Fixture::new("declared-secrets-guard");
    let home = fixture.project().join(".resolute");
    std::fs::create_dir_all(&home).expect("a project home");
    std::fs::write(
        home.join("config.toml"),
        format!("secrets_file = \"{NAMED}\"\n"),
    )
    .expect("a project configuration");

    assert_eq!(
        resolute::tools::call::operators_own_config(&home.join(NAMED)).unwrap().as_deref(),
        Some(NAMED),
        "an agent's write to the operator's own credential file is not refused when \
         the configuration named that file"
    );
    assert_eq!(
        resolute::tools::call::operators_own_config(&home.join("config.toml")).unwrap().as_deref(),
        Some("config.toml"),
        "the configuration itself stopped being the operator's"
    );
    assert_eq!(
        resolute::tools::call::operators_own_config(&home.join("handoff.md")).unwrap(),
        None,
        "the guard reaches past the operator's own file"
    );
    assert_eq!(
        resolute::tools::call::operators_own_config(&home.join("secrets.toml")).unwrap(),
        None,
        "a file this home does not use is refused by name alone"
    );
}

#[test]
fn the_refusal_for_a_credential_names_the_file_this_home_uses() {
    let fixture = Fixture::new("declared-secrets-refusal");
    a_home_that_names_its_file(&fixture);

    let said = fixture
        .cli(&["config", "set", "model.api_key", "tk-or-v1-typed-here"])
        .all();
    assert!(
        said.contains(NAMED),
        "the refusal sends the operator to a file their configuration does not name:\n{said}"
    );
}

const THE_RESOLVER: &str = "config/load.rs";

fn product_sources() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect(&root, &mut files);
    files.sort();
    files
        .iter()
        .filter_map(|path| {
            let rel = path
                .strip_prefix(&root)
                .ok()?
                .display()
                .to_string()
                .replace('\\', "/");
            let text = reads::must_read(path);
            Some((rel, source::strip_test_blocks(&text)))
        })
        .collect()
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn nowhere_else_builds_a_credential_path_out_of_a_literal_name() {
    let literal = format!("{}secrets.toml{}", '"', '"');
    let sources = product_sources();
    assert!(
        sources.len() > 200,
        "the walk read {} files, so finding nothing proves nothing",
        sources.len()
    );

    let resolver = sources
        .iter()
        .find(|(rel, _)| rel == THE_RESOLVER)
        .unwrap_or_else(|| panic!("{THE_RESOLVER} was not read by the walk"));
    assert!(
        resolver.1.contains(&literal),
        "the walk cannot see the name even where it is declared, so it cannot see it \
         anywhere else either"
    );

    let elsewhere: Vec<&str> = sources
        .iter()
        .filter(|(rel, text)| rel != THE_RESOLVER && text.contains(&literal))
        .map(|(rel, _)| rel.as_str())
        .collect();
    assert!(
        elsewhere.is_empty(),
        "these name the credential file as a literal instead of asking the one \
         resolver, so a home that declares `secrets_file` is read one way and written \
         another: {elsewhere:?}"
    );
}

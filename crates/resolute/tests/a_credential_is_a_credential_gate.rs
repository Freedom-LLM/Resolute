mod common;

use common::Fixture;

const NAMED_LIKE_A_KEY: &str = "kept-0000-named-like-a-key";
const NAMED_LIKE_NOTHING: &str = "kept-0000-named-like-nothing";

fn a_home(fixture: &Fixture) {
    fixture.write_config(&format!(
        "[secrets]\napi_key = \"{NAMED_LIKE_A_KEY}\"\nmykey = \"{NAMED_LIKE_NOTHING}\"\n"
    ));
}

#[test]
fn everything_under_the_secrets_table_is_a_credential_whatever_it_is_called() {
    let fixture = Fixture::new("credential-naming");
    a_home(&fixture);

    let shown = fixture.cli(&["config", "show"]).all();
    assert!(
        !shown.contains(NAMED_LIKE_NOTHING),
        "`config show` printed a credential whose name does not read like one, and \
         the manual says this file is safe to paste into a bug report:\n{shown}"
    );
    assert!(
        !shown.contains(NAMED_LIKE_A_KEY),
        "`config show` printed a credential:\n{shown}"
    );

    let listed = fixture.cli(&["config", "show", "--secrets"]).all();
    for named in ["secrets.api_key", "secrets.mykey"] {
        assert!(
            listed.contains(named),
            "`config show --secrets` does not name `{named}`, so an operator is never \
             told a credential is there:\n{listed}"
        );
    }

    let asked = fixture.cli(&["config", "get", "secrets.mykey"]).all();
    assert!(
        !asked.contains(NAMED_LIKE_NOTHING),
        "`config get` printed a credential:\n{asked}"
    );
}

#[test]
fn a_credential_the_redactor_is_seeded_with_is_every_one_the_configuration_holds() {
    let fixture = Fixture::new("credential-redaction");
    a_home(&fixture);
    let held = resolute::config::load(&resolute::config::load::Paths {
        system_dir: fixture.root.join("nothing-here"),
        user_dir: fixture.home(),
        project_dir: fixture.root.join("nothing-here"),
    })
    .unwrap_or_else(|err| panic!("the configuration must load:\n{err}"));

    let seeded: Vec<String> = resolute::sandbox::redaction::configured_secret_values(held.table())
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    for named in ["secrets.api_key", "secrets.mykey"] {
        assert!(
            seeded.iter().any(|path| path == named),
            "the redactor is never told about `{named}`, so its value stays in the \
             session log wherever it appears: {seeded:?}"
        );
    }

    let redactor = resolute::sandbox::redaction::seed_from_config(
        resolute::sandbox::redaction::Redactor::new(),
        &held,
    );
    let (line, _) = redactor.redact(&format!(
        "curl -H 'x: {NAMED_LIKE_NOTHING}' https://example.test"
    ));
    assert!(
        !line.contains(NAMED_LIKE_NOTHING),
        "a credential whose name does not read like one survives into the log:\n{line}"
    );
}

#[test]
fn control_a_setting_that_is_not_a_credential_is_printed() {
    let fixture = Fixture::new("credential-control");
    fixture.write_config("[model]\nid = \"vendor/named\"\nbackend = \"openrouter\"\n");
    let shown = fixture.cli(&["config", "show"]).all();
    assert!(
        shown.contains("vendor/named"),
        "an ordinary setting is hidden, so the assertions above would pass with \
         everything hidden:\n{shown}"
    );
}

#[test]
fn a_reference_finds_a_credential_written_inline() {
    let fixture = Fixture::new("credential-inline");
    fixture.write_config(&format!(
        "[model]\napi_key = \"secrets:mykey\"\n\n[secrets]\nmykey = \"{NAMED_LIKE_NOTHING}\"\n"
    ));
    let held = resolute::config::load(&resolute::config::load::Paths {
        system_dir: fixture.root.join("nothing-here"),
        user_dir: fixture.home(),
        project_dir: fixture.root.join("nothing-here"),
    })
    .unwrap_or_else(|err| panic!("the configuration must load:\n{err}"));

    assert_eq!(
        held.get("model.api_key").and_then(|e| e.node.as_str()),
        Some(NAMED_LIKE_NOTHING),
        "a `secrets:` reference to a credential written in the same file resolves to \
         nothing, and the manual gives that as one of the three places a credential \
         can live"
    );
    let warnings: Vec<String> = held.warnings().map(|w| w.to_string()).collect();
    assert!(
        !warnings.iter().any(|w| w.contains("mykey")),
        "the loader warns that a reference it resolved names nothing: {warnings:?}"
    );
}

#[test]
fn a_secrets_file_wins_over_the_same_name_written_inline() {
    let fixture = Fixture::new("credential-precedence");
    fixture.write_config(&format!(
        "[model]\napi_key = \"secrets:mykey\"\n\n[secrets]\nmykey = \"{NAMED_LIKE_NOTHING}\"\n"
    ));
    std::fs::write(
        fixture.home().join("secrets.toml"),
        format!("mykey = \"{NAMED_LIKE_A_KEY}\"\n"),
    )
    .expect("a secrets file");

    let held = resolute::config::load(&resolute::config::load::Paths {
        system_dir: fixture.root.join("nothing-here"),
        user_dir: fixture.home(),
        project_dir: fixture.root.join("nothing-here"),
    })
    .unwrap_or_else(|err| panic!("the configuration must load:\n{err}"));

    assert_eq!(
        held.get("model.api_key").and_then(|e| e.node.as_str()),
        Some(NAMED_LIKE_A_KEY),
        "the file at mode 600 does not win over the same name written into a file \
         that is meant to be shareable"
    );
}

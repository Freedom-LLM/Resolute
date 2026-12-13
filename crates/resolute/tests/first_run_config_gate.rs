mod common;

use common::Fixture;

const LOADERS: &[&[&str]] = &[
    &["config", "show"],
    &["config", "check"],
    &["daemon", "status"],
];

const FALSE_ALARM: &str = "No valid configuration found";

#[test]
fn the_config_the_product_writes_is_not_called_invalid() {
    let fixture = Fixture::new("first-run-config");

    let written = fixture.cli(&["setup", "doctor"]);
    assert!(
        written.ok,
        "`setup doctor` failed on a fresh home: {}{}",
        written.stdout, written.stderr
    );
    let path = fixture.home().join("config.toml");
    assert!(
        path.is_file(),
        "the product did not write a config.toml on first use"
    );
    let body = std::fs::read_to_string(&path).expect("read the file the product wrote");
    assert!(
        body.lines()
            .filter(|line| !line.trim().is_empty())
            .all(|line| line.trim_start().starts_with('#')),
        "the shipped reference config is no longer all comments, so this gate \
         is measuring something else: {body}"
    );

    for args in LOADERS {
        let run = fixture.cli(args);
        let said = format!("{}{}", run.stdout, run.stderr);
        assert!(
            !said.contains(FALSE_ALARM),
            "`resolute {}` called the product's own config invalid: {said}",
            args.join(" ")
        );
    }
}

#[test]
fn a_key_the_schema_does_not_know_is_still_reported() {
    let fixture = Fixture::new("first-run-config-control");
    fixture.write_config("# a comment, and then a key nothing knows\nnot_a_real_key = 1\n");

    let run = fixture.cli(&["config", "show"]);
    let said = format!("{}{}", run.stdout, run.stderr);
    assert!(
        said.contains("not_a_real_key"),
        "a key nothing recognizes was accepted in silence: {said}"
    );
    assert!(
        !said.contains(FALSE_ALARM),
        "an unrecognized key was answered with a blanket verdict on the whole \
         file rather than by name: {said}"
    );
}

#[test]
fn a_config_that_is_not_toml_is_refused_with_its_line() {
    let fixture = Fixture::new("first-run-config-format");
    fixture.write_config("default_mode: rebel\n");

    let run = fixture.cli(&["config", "show"]);
    let said = format!("{}{}", run.stdout, run.stderr);
    assert!(
        said.contains("Syntax error"),
        "a file in the wrong format was not refused: {said}"
    );
    assert!(
        said.contains("line 1"),
        "the refusal did not say where: {said}"
    );
}

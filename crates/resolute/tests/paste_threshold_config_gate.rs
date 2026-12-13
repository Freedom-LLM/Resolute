mod common;

use common::{FakeProvider, Fixture, Reply};

fn bracketed(content: &str) -> String {
    format!("\x1b[200~{content}\x1b[201~")
}

fn six_lines() -> String {
    (1..=6)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn run_with(fixture: &Fixture, extra_config: &str, typed: &str) -> String {
    let provider = FakeProvider::start(vec![Reply::text("Read it.")]);
    fixture.write_config(&format!(
        "{extra_config}\n[model]\nbackend = \"custom\"\nid = \"test/model\"\n\
         base_url = \"{url}\"\napi_key = \"tk-gate-paste-0001\"\n",
        url = provider.base_url(),
    ));
    fixture.cli_stdin(&["run"], typed).all()
}

const PLACEHOLDER: &str = "[Pasted text #";

#[test]
fn gate_a_configured_line_threshold_is_the_one_in_force() {
    let fixture = Fixture::new("paste-threshold");

    let default_run = run_with(&fixture, "", &format!("{}\n", bracketed(&six_lines())));
    assert!(
        default_run.contains(PLACEHOLDER),
        "six lines did not collapse at the default threshold of five, so this \
         gate is not reaching the paste path at all:\n{default_run}"
    );

    let raised = Fixture::new("paste-threshold-raised");
    let out = run_with(
        &raised,
        "paste_collapse_threshold = 20\npaste_collapse_char_threshold = 100000\n",
        &format!("{}\n", bracketed(&six_lines())),
    );
    assert!(
        !out.contains(PLACEHOLDER),
        "`paste_collapse_threshold = 20` was configured and a six-line \
         paste still collapsed, so the key is declared and not read:\n{out}"
    );
}

#[test]
fn gate_zero_disables_collapsing_entirely() {
    let big = format!("{}\n{}", six_lines(), "x".repeat(5_000));

    let default_fixture = Fixture::new("paste-zero-control");
    let collapsed = run_with(&default_fixture, "", &format!("{}\n", bracketed(&big)));
    assert!(
        collapsed.contains(PLACEHOLDER),
        "the control paste did not collapse by default, so the assertion below \
         proves nothing:\n{collapsed}"
    );

    let fixture = Fixture::new("paste-zero");
    let out = run_with(
        &fixture,
        "paste_collapse_threshold = 0\npaste_collapse_char_threshold = 0\n",
        &format!("{}\n", bracketed(&big)),
    );
    assert!(
        !out.contains(PLACEHOLDER),
        "both thresholds are `0`, which disables collapsing, and the \
         paste was still collapsed:\n{out}"
    );
}

#[test]
fn gate_a_collapsed_paste_is_kept_in_the_data_root_the_session_runs_on() {
    let fixture = Fixture::new("paste-data-root");
    let out = run_with(&fixture, "", &format!("{}\n", bracketed(&six_lines())));
    let held = out
        .split(PLACEHOLDER)
        .nth(1)
        .and_then(|rest| rest.split("-> ").nth(1))
        .and_then(|rest| rest.split(']').next())
        .unwrap_or_else(|| panic!("the paste did not collapse, so where it is kept was not measured:\n{out}"));
    let held = std::path::Path::new(held.trim());
    assert!(
        held.starts_with(fixture.home().join("pastes")),
        "a collapsed paste was kept at {} instead of in the data root the session runs on ({}): text the operator pasted \
         left the data root that backup, export and delete cover",
        held.display(),
        fixture.home().display()
    );
}

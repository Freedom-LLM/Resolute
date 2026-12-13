mod common;

use common::{FakeProvider, Fixture, Reply};

const SHIPPED: &[&str] = &[
    "repo-triage",
    "commit-hygiene",
    "pr-review",
    "test-runner",
    "debug-flow",
    "release-checklist",
    "docker-compose",
    "ci-pipeline",
    "deps-update",
    "docs-sync",
];

const NOT_SHIPPED: &[&str] = &["secrets-audit", "config-layering"];

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

#[test]
fn gate_ten_skills_ship_and_are_listed_on_a_bare_install() {
    let fixture = Fixture::new("fps-list");
    let run = fixture.cli(&["skills", "list"]);
    assert!(run.ok, "{}", run.all());
    let out = run.all();

    assert!(
        out.contains("10 skill(s) installed"),
        "a bare install does not list ten skills:\n{out}"
    );
    for name in SHIPPED {
        assert!(out.contains(name), "`{name}` is not shipped:\n{out}");
    }
    for name in NOT_SHIPPED {
        assert!(
            !out.contains(name),
            "`{name}` is not a shipped skill and is listed:\n{out}"
        );
    }
    assert_eq!(
        out.matches("[built-in]").count(),
        SHIPPED.len(),
        "the ten are not all reported as built-in:\n{out}"
    );
    assert!(
        !out.contains("[local]"),
        "a compiled-in skill is reported as the operator's own file:\n{out}"
    );
}

#[test]
fn gate_every_shipped_skill_opens_and_carries_a_procedure() {
    let fixture = Fixture::new("fps-expand");
    for name in SHIPPED {
        let run = fixture.cli(&["skills", "expand", name]);
        assert!(run.ok, "`{name}` would not expand: {}", run.all());
        let body = run.all();
        assert!(
            body.len() > 400,
            "`{name}` expanded to {} bytes, which is a stub rather than a \
             procedure",
            body.len()
        );
        let steps = body
            .lines()
            .filter(|line| {
                let t = line.trim_start();
                t.starts_with("## ") && t.chars().any(|c| c.is_ascii_digit())
            })
            .count();
        assert!(
            steps >= 3,
            "`{name}` has {steps} numbered steps: an explainer, not a procedure"
        );
        let lowered = body.to_lowercase();
        assert!(
            ["stop", "do not", "never", "refuse"]
                .iter()
                .any(|m| lowered.contains(m)),
            "`{name}` names nothing it will not do, so it is advice"
        );
    }
}

#[test]
fn gate_no_shipped_skills_index_line_spans_more_than_one_line() {
    let fixture = Fixture::new("fps-index");
    for name in SHIPPED {
        let run = fixture.cli(&["skills", "expand", name]);
        assert!(run.ok, "{}", run.all());
        let first = run
            .all()
            .lines()
            .find(|line| line.starts_with(&format!("{name}:")))
            .unwrap_or_else(|| panic!("`{name}` printed no index line:\n{}", run.all()))
            .to_string();
        assert!(
            first.trim_end().ends_with(')'),
            "`{name}`'s index line is cut off, so it continues on the next line: {first:?}"
        );
        assert!(
            first.contains("use when:"),
            "`{name}`'s index line lost its when_to_use: {first:?}"
        );
    }
}

#[test]
fn gate_a_shipped_skill_reaches_the_model_when_it_invokes_one() {
    let provider = FakeProvider::start(vec![
        Reply::tool("skill__debug-flow", "{}"),
        Reply::text("Reproducing first, then I will look at the cause."),
    ]);
    let fixture = Fixture::new("fps-invoke");
    fixture.write_config(&model_config(&provider));

    let run = fixture.cli(&["run", "the parser is crashing, work out why"]);
    assert!(run.ok, "{}", run.all());

    let sent = provider.requests();
    assert!(
        sent.len() >= 2,
        "the turn never came back for a second request: {sent:?}"
    );

    let first = serde_json::to_string(&sent[0]).expect("serializes");
    assert!(
        first.contains("skill__debug-flow"),
        "the shipped skill was not offered to the model as a tool"
    );

    let second = serde_json::to_string(&sent[1]).expect("serializes");
    assert!(
        second.contains("Reproduce it before you explain it"),
        "the skill's instructions never reached the model"
    );
    assert!(
        second.contains("do not") || second.contains("Refused is not timed out"),
        "the body reached the model without the discipline in it"
    );
}

#[test]
fn control_the_body_is_not_in_the_prefix_before_it_is_invoked() {
    let provider = FakeProvider::start(vec![Reply::text("Nothing to do.")]);
    let fixture = Fixture::new("fps-prefix");
    fixture.write_config(&model_config(&provider));

    let run = fixture.cli(&["run", "say nothing"]);
    assert!(run.ok, "{}", run.all());

    let sent = provider.requests();
    let first = serde_json::to_string(&sent[0]).expect("serializes");
    assert!(
        !first.contains("Reproduce it before you explain it"),
        "a skill's full body is in the prefix before anything invoked it"
    );
    assert!(
        first.contains("debug-flow: Systematic debugging methodology (use when:"),
        "the shipped skill's index line is absent or compressed, so the model \
         cannot see what it is for"
    );
}

#[test]
fn control_an_operators_own_skill_of_the_same_name_wins() {
    let fixture = Fixture::new("fps-override");
    let dir = fixture.home().join("skills").join("pr-review");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[skill]\nname = \"pr-review\"\nversion = \"9.9.9\"\n\
         summary = \"My own review checklist\"\n\
         when_to_use = \"When I say so.\"\nlicense = \"MIT\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("instructions.md"),
        "# Mine\n\nRead the tests first, then everything else.\n",
    )
    .unwrap();

    let list = fixture.cli(&["skills", "list"]);
    assert!(list.ok, "{}", list.all());
    let out = list.all();
    assert!(
        out.contains("9.9.9"),
        "the built-in shadowed the operator's own skill:\n{out}"
    );
    assert!(
        out.contains("My own review checklist"),
        "the operator's summary is not the one shown:\n{out}"
    );
    assert!(
        out.contains("10 skill(s) installed"),
        "both copies are listed:\n{out}"
    );

    let expand = fixture.cli(&["skills", "expand", "pr-review"]);
    assert!(expand.ok, "{}", expand.all());
    assert!(
        expand
            .all()
            .contains("Read the tests first, then everything else."),
        "the built-in's body was returned for the operator's own skill:\n{}",
        expand.all()
    );
    assert!(
        !expand.all().contains("Separate findings from preferences"),
        "the built-in's body leaked into the operator's skill:\n{}",
        expand.all()
    );

    for name in SHIPPED.iter().filter(|n| **n != "pr-review") {
        assert!(out.contains(name), "`{name}` was lost:\n{out}");
    }
}

#[test]
fn control_doctor_and_the_slot_do_not_report_a_skill_that_cannot_be_opened() {
    let fixture = Fixture::new("fps-openable");
    let list = fixture.cli(&["skills", "list"]);
    assert!(list.ok, "{}", list.all());

    let listed: Vec<String> = list
        .all()
        .lines()
        .filter(|line| line.contains("[built-in]") || line.contains("[local]"))
        .filter_map(|line| line.split_whitespace().next().map(str::to_string))
        .collect();
    assert_eq!(listed.len(), SHIPPED.len(), "listed: {listed:?}");
    for name in &listed {
        let run = fixture.cli(&["skills", "expand", name]);
        assert!(
            run.ok,
            "`{name}` is listed and cannot be opened: {}",
            run.all()
        );
    }
}

#[test]
fn gate_resolute_list_agrees_with_the_type_specific_surfaces() {
    let fixture = Fixture::new("fps-listall");
    let run = fixture.cli(&["list"]);
    assert!(run.ok, "{}", run.all());
    let out = run.all();

    assert!(
        !out.contains("Nothing is installed yet"),
        "the command that shows every type reports an empty machine:\n{out}"
    );
    for name in SHIPPED {
        assert!(
            out.contains(name),
            "`{name}` is missing from `list`:\n{out}"
        );
    }
    assert!(
        out.contains("deep-reasoning"),
        "the built-in mode is missing:\n{out}"
    );
    assert!(
        out.contains("minuteman"),
        "the built-in agent is missing:\n{out}"
    );
    assert_eq!(
        out.matches("built-in").count(),
        SHIPPED.len() + 2,
        "the provenance word is wrong or missing on some rows:\n{out}"
    );

    let skills = fixture.cli(&["skills", "list"]);
    assert!(skills.ok, "{}", skills.all());
    assert!(
        skills.all().contains("[built-in]"),
        "`skills list` and `list` disagree about the word:\n{}",
        skills.all()
    );
}

#[test]
fn control_an_installed_contribution_of_the_same_name_is_the_one_listed() {
    let fixture = Fixture::new("fps-listover");
    let dir = fixture.home().join("skills").join("docs-sync");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[skill]\nname = \"docs-sync\"\nversion = \"7.7.7\"\n\
         summary = \"My own docs routine\"\n\
         when_to_use = \"When I say so.\"\nlicense = \"MIT\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("instructions.md"), "# Mine\n\nDo it my way.\n").unwrap();

    let run = fixture.cli(&["list"]);
    assert!(run.ok, "{}", run.all());
    let out = run.all();
    assert!(
        out.contains("7.7.7"),
        "the built-in shadowed theirs:\n{out}"
    );
    assert_eq!(
        named_skill_rows(&out, "docs-sync"),
        1,
        "both copies are listed:\n{out}"
    );
    assert_eq!(
        out.matches("built-in").count(),
        SHIPPED.len() + 1,
        "the operator's own copy is still reported as built-in:\n{out}"
    );
}

fn named_skill_rows(output: &str, name: &str) -> usize {
    output.lines().filter(|line| {
        let mut columns = line.split_whitespace();
        columns.next() == Some("skill") && columns.next() == Some(name)
    }).count()
}

#[test]
fn the_row_counter_distinguishes_prose_and_repeated_rows() {
    let width = "docs-sync".len();
    let row = format!(
        "{:<8}  {:<width$}  {:<10} {}\n",
        "skill", "docs-sync", "7.7.7", "local"
    );
    let summary = format!("{:<8}  {:<width$}  {}\n", "", "", "My own docs routine");
    let displaces = format!(
        "{:<8}  {:<width$}  This one is in force. Without it, the skill `docs-sync` that \
         ships with Resolute would run instead.\n",
        "", ""
    );
    assert_eq!(
        named_skill_rows(&format!("{row}{summary}{displaces}"), "docs-sync"),
        1,
        "a summary line and the sentence about what this displaces read as rows"
    );
    assert_eq!(
        named_skill_rows(&format!("{row}{summary}{displaces}{row}"), "docs-sync"),
        2,
        "two rows of the same name read as one"
    );
}
